//! The pages of the workshop as the rider uses them (spec 4T): the marker,
//! the previews, the box and its button, without an app around them.

use super::super::model::tests::World;
use super::super::order::Access;
use super::*;
use ocw_core::ProfileId;

/// A world with `hearts`, its workshop on the page `row`.
fn on(row: RowId, group: Option<GroupId>, hearts: i64) -> (World, Workshop) {
    let mut world = World::new();
    let now = world.wallet.balance("Ann");
    world.wallet.grant("Ann", hearts - now);
    let mut w = world.open();
    world.step(&mut w, &[Act::OpenRow(row, group)]);
    (world, w)
}

fn view(world: &World, w: &Workshop) -> PageView {
    world.with_ctx(w, |w, c| w.panel_view(c)).expect("a page")
}

fn the_box_of(world: &World, w: &Workshop) -> BoxView {
    view(world, w).buy.expect("a box")
}

fn mark(w: &Workshop) -> Target {
    w.page.as_ref().unwrap().mark
}

/// The choice of the page with the part `id` (or another name).
fn named(world: &World, w: &Workshop, name: &str) -> Target {
    world
        .with_ctx(w, |w, c| w.target_named(c, name))
        .unwrap_or_else(|| panic!("no {name}"))
}

fn lines(out: Vec<Out>) -> Vec<String> {
    out.into_iter()
        .map(|o| match o {
            Out::Line(l) => l,
            o => panic!("{o:?}"),
        })
        .collect()
}

/// The label follows the visible choice. Neither preview nor try-on
/// spends hearts, and only a preview offers the next press.
#[test]
fn preview_says_what_pressing_does_then_clears() {
    let (world, mut w) = on(RowId::Wheels, None, 5000);
    let label =
        |w: &Workshop, by| world.with_ctx(w, |w, c| w.panel_with_preview(c, Some(by)).unwrap().1);
    assert!(label(&w, ActiveInput::Keyboard).is_none());
    assert!(world.step(&mut w, &[Act::Right]).is_empty());
    assert!(
        label(&w, ActiveInput::Keyboard)
            .unwrap()
            .ends_with("Enter to try on")
    );
    assert!(
        label(&w, ActiveInput::Gamepad)
            .unwrap()
            .ends_with("A to try on")
    );
    assert!(world.step(&mut w, &[Act::Confirm]).is_empty());
    assert!(label(&w, ActiveInput::Keyboard).is_none());
    assert_eq!(the_box_of(&world, &w).buttons[0].target, Target::Buy);
    let (world, mut w) = on(RowId::Beard, Some(GroupId::Char(CharSlot::Beard)), 0);
    let choice = Target::Choice {
        group: index(RowId::Beard, GroupId::Char(CharSlot::Beard)),
        at: 3,
    };
    let label = |w: &Workshop| {
        world.with_ctx(w, |w, c| {
            w.panel_with_preview(c, Some(ActiveInput::Mouse)).unwrap().1
        })
    };
    assert!(world.step(&mut w, &[Act::Hover(Some(choice))]).is_empty());
    assert!(label(&w).unwrap().ends_with("Click to select"));
    assert!(world.step(&mut w, &[Act::Hover(None)]).is_empty());
    assert_eq!(label(&w), None);
}

/// The arrows, the pad and a hover only show; a press on a part that costs
/// hearts tries it on; one box says what it is, and its button sends one
/// line. A press on the fitted one takes it off again.
#[test]
fn the_marker_shows_a_press_tries_on_and_one_button_buys() {
    let (world, mut w) = on(RowId::Wheels, None, 5000);
    let first = mark(&w);
    assert!(matches!(first, Target::Choice { at: 0, .. }), "{first:?}");
    let bare = world.with_ctx(&w, |w, c| w.stand_look(c));
    assert!(world.step(&mut w, &[Act::Right]).is_empty());
    let one = world.with_ctx(&w, |w, c| w.stand_look(c));
    assert_ne!(one, bare, "shown on the stand");
    assert!(view(&world, &w).buy.is_none(), "nothing in the box yet");
    // The pointer elsewhere: what is fitted shows.
    world.step(&mut w, &[Act::Hover(None)]);
    assert_eq!(world.with_ctx(&w, |w, c| w.stand_look(c)), bare);
    // Enter tries on, also without the marker on it any more.
    assert!(world.step(&mut w, &[Act::Confirm]).is_empty());
    world.step(&mut w, &[Act::Hover(None)]);
    assert_eq!(world.with_ctx(&w, |w, c| w.stand_look(c)), one);
    let b = the_box_of(&world, &w);
    assert_eq!(b.buttons.len(), 1, "one clear button: {b:?}");
    assert_eq!(b.buttons[0].look, Look::Gold);
    // (Twice in one frame is one purchase.)
    let out = lines(world.step(&mut w, &[Act::Action, Act::Action]));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("workshop.buy wheels."), "{out:?}");
    // The fitted one takes off what was tried.
    world.step(&mut w, &[Act::Press(first)]);
    assert!(view(&world, &w).buy.is_none());
    assert_eq!(world.with_ctx(&w, |w, c| w.stand_look(c)), bare);
}

/// Leaving a page with something tried on: the list says that nothing was
/// bought, until the next press; after a look only it says nothing.
#[test]
fn leaving_says_not_bought_only_after_a_try() {
    let (world, mut w) = on(RowId::Wheels, None, 5000);
    world.step(&mut w, &[Act::Right]);
    world.step(&mut w, &[Act::Back]);
    assert!(
        view(&world, &w)
            .above
            .iter()
            .all(|l| l != order::NOT_BOUGHT)
    );
    assert!(
        matches!(mark(&w), Target::Row(_)),
        "on the row it came from"
    );
    world.step(&mut w, &[Act::Confirm]);
    world.step(&mut w, &[Act::Right, Act::Confirm]);
    let out = world.step(&mut w, &[Act::Back]);
    assert!(out.is_empty(), "{out:?}");
    assert!(
        view(&world, &w)
            .above
            .iter()
            .any(|l| l == order::NOT_BOUGHT)
    );
    world.step(&mut w, &[Act::Down]);
    assert!(
        view(&world, &w)
            .above
            .iter()
            .all(|l| l != order::NOT_BOUGHT)
    );
    // Another tab says it too.
    world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
    world.step(&mut w, &[Act::Right, Act::Confirm, Act::SlotNext]);
    let v = view(&world, &w);
    assert_eq!(v.tabs.1, 1);
    assert!(
        v.above.iter().any(|l| l == order::NOT_BOUGHT),
        "{:?}",
        v.above
    );
}

/// Without an *Undo* (an account) every purchase asks once; the keyboard's
/// buy key is no answer, *Cancel* keeps everything as it was.
#[test]
fn without_undo_a_purchase_asks_first() {
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    world.undo = false;
    world.step(&mut w, &[Act::Right, Act::Confirm]);
    assert!(world.step(&mut w, &[Act::Action]).is_empty(), "only asked");
    let b = the_box_of(&world, &w);
    assert!(b.name.starts_with("Buy "), "{b:?}");
    let t: Vec<_> = b.buttons.iter().map(|b| b.target).collect();
    assert_eq!(t, [Target::Yes, Target::No]);
    assert!(world.step(&mut w, &[Act::Action]).is_empty());
    // Everything else waits for the answer.
    let tab = view(&world, &w).tabs.1;
    world.step(&mut w, &[Act::SlotNext, Act::Press(Target::Tab(2))]);
    assert_eq!(view(&world, &w).tabs.1, tab);
    world.step(&mut w, &[Act::Press(Target::No)]);
    let b = the_box_of(&world, &w);
    assert_eq!(b.buttons[0].target, Target::Buy, "still tried on");
    world.step(&mut w, &[Act::Action]);
    let out = lines(world.step(&mut w, &[Act::Confirm]));
    assert!(out[0].starts_with("workshop.buy "), "{out:?}");
}

/// Selling always asks, and the marked answer keeps the part.
#[test]
fn selling_asks_and_enter_keeps_it() {
    let (mut world, _) = on(RowId::Wheels, None, 5000);
    let cat = ocw_assets::shipped::catalogue();
    let bike = world.wallet.get("Ann").unwrap().bikes[0].id.clone();
    world
        .wallet
        .buy(cat, "Ann", &bike, "tyres.road.performance")
        .unwrap();
    let mut w = world.open();
    world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
    let t = named(&world, &w, "tyres.road.performance");
    world.step(&mut w, &[Act::Press(t)]);
    let b = the_box_of(&world, &w);
    assert_eq!(b.buttons[0].target, Target::Sell);
    world.step(&mut w, &[Act::Press(Target::Sell)]);
    assert_eq!(mark(&w), Target::No);
    assert!(world.step(&mut w, &[Act::Confirm]).is_empty(), "kept");
    world.step(&mut w, &[Act::Press(Target::Sell)]);
    let out = lines(world.step(&mut w, &[Act::Press(Target::Yes)]));
    assert!(out[0].starts_with("workshop.sell "), "{out:?}");
}

/// After a purchase the box says so and offers *Undo*, once; trying the
/// next thing on takes its place.
#[test]
fn undo_is_offered_in_the_box() {
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    world.offer = Some(("Fitted for 9 ♥".into(), true));
    let b = the_box_of(&world, &w);
    assert_eq!(b.name, "Fitted for 9 ♥");
    assert_eq!(b.buttons[0].target, Target::Undo);
    let out = lines(world.step(&mut w, &[Act::Press(Target::Undo)]));
    assert_eq!(out, ["workshop.undo"]);
    world.step(&mut w, &[Act::Right, Act::Confirm]);
    assert_eq!(the_box_of(&world, &w).buttons[0].target, Target::Buy);
    // Without a way back it only says what happened.
    world.offer = Some(("Fitted for 9 ♥".into(), false));
    world.step(&mut w, &[Act::Press(Target::Tab(0))]);
    world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
    assert!(the_box_of(&world, &w).buttons.is_empty());
}

/// Short of hearts, signed out and offline: everything can be tried on, the
/// button says why it buys nothing.
#[test]
fn the_button_says_why_it_buys_nothing() {
    for (access, hearts, label, line) in [
        (Access::Open, 10, "short", None),
        (Access::SignedOut, 5000, "Sign in", Some("account signin")),
        (Access::Offline, 5000, "Offline", None),
    ] {
        let (mut world, mut w) = on(RowId::Wheels, None, hearts);
        world.access = access;
        world.step(&mut w, &[Act::Right, Act::Confirm]);
        let b = the_box_of(&world, &w);
        assert!(b.buttons[0].label.contains(label), "{b:?}");
        let out = lines(world.step(&mut w, &[Act::Action]));
        assert_eq!(out.first().map(String::as_str), line, "{access:?}");
        // A press on a colour or a free thing keeps nothing either there.
        if access != Access::Open {
            world.step(&mut w, &[Act::OpenRow(RowId::Frame, Some(GroupId::Paint))]);
            let out = world.step(&mut w, &[Act::Right, Act::Confirm]);
            assert!(out.is_empty(), "{access:?}: {out:?}");
        }
    }
}

/// Signed out and offline a value is really tried: − / + go on from what
/// shows, digits make one number, the panel says what the rider wears, and
/// nothing is sent; back at what is on nothing is tried any more.
#[test]
fn values_are_tried_where_nothing_can_be_kept() {
    for access in [Access::SignedOut, Access::Offline] {
        let (mut world, mut w) = on(RowId::Jersey, Some(GroupId::Number), 0);
        world.access = access;
        let group = index(RowId::Jersey, GroupId::Number);
        let n = |w: &Workshop| world.with_ctx(w, |w, c| w.rider_look(c).0.design.number);
        let says = |w: &Workshop| {
            let v = view(&world, w);
            let mut l = v.blocks.into_iter().filter_map(|b| match b {
                BlockView::Value {
                    group: g, value, ..
                } if g == group => Some(value),
                _ => None,
            });
            l.next().unwrap()
        };
        let plus = Act::Press(Target::Step { group, by: 1 });
        for _ in 0..5 {
            assert!(world.step(&mut w, &[plus]).is_empty());
        }
        assert_eq!((n(&w), says(&w).as_str()), (5, "5"), "{access:?}");
        assert!(world.settle(&mut w).is_empty(), "nothing is kept");
        assert_eq!((n(&w), says(&w).as_str()), (5, "5"), "it stays shown");
        world.step(&mut w, &[Act::Digit(4)]);
        world.step(&mut w, &[Act::Digit(2)]);
        assert_eq!((n(&w), says(&w).as_str()), (42, "42"));
        assert!(world.step(&mut w, &[Act::Confirm]).is_empty());
        assert_eq!(n(&w), 42, "Enter only ends the typing");
        assert_eq!(the_box_of(&world, &w).buttons[0].target, Target::Buy);
        // The on-screen keys begin with it, too.
        world.step(&mut w, &[Act::Press(Target::Value(group))]);
        assert!(the_box_of(&world, &w).name.ends_with(" 42"));
        world.step(&mut w, &[Act::Press(Target::Key(NumberKey::Erase))]);
        assert_eq!(n(&w), 4);
        world.step(&mut w, &[Act::Press(Target::Key(NumberKey::None))]);
        world.step(&mut w, &[Act::Press(Target::Key(NumberKey::Ok))]);
        assert_eq!(says(&w), "None");
        assert!(view(&world, &w).buy.is_none(), "as it was: nothing tried");
        // The slider of the age.
        let age = GroupId::Char(CharSlot::Age);
        world.step(&mut w, &[Act::OpenRow(RowId::Face, Some(age))]);
        let group = index(RowId::Face, age);
        let now = |w: &Workshop| world.with_ctx(w, |w, c| w.rider_look(c).0.character);
        let mut seen = vec![now(&w)];
        for by in [-1, -1, 1, 1, 1] {
            world.step(&mut w, &[Act::Press(Target::Step { group, by })]);
            if seen.last() != Some(&now(&w)) {
                seen.push(now(&w));
            }
        }
        assert!(seen.len() > 3, "{access:?}: {}", seen.len());
        world.step(&mut w, &[Act::Back]);
        let above = view(&world, &w).above;
        assert!(above.iter().all(|l| l != order::NOT_BOUGHT), "{above:?}");
    }
}

/// With an account the answer takes a moment: until then the box says so
/// and sells nothing, a refusal is read with the part still tried on, and
/// the frames are not there – they are bought as bikes.
#[test]
fn the_accounts_answer_is_waited_for_and_read() {
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    world.undo = false;
    world.step(&mut w, &[Act::Right, Act::Confirm, Act::Action]);
    assert_eq!(lines(world.step(&mut w, &[Act::Confirm])).len(), 1);
    world.waiting = true;
    let b = the_box_of(&world, &w);
    assert_eq!(b.buttons[0].label, order::WAITING);
    assert_eq!(b.buttons[0].look, Look::Off);
    let more = [Act::Action, Act::Confirm, Act::Press(Target::Yes)];
    assert!(world.step(&mut w, &more).is_empty(), "paid once");
    // A bike is not tried on any longer then.
    world.step(&mut w, &[Act::OpenRow(RowId::MyBikes, None)]);
    assert_eq!(the_box_of(&world, &w).name, order::WAITING);
    // Refused: why, above the button.
    world.waiting = false;
    world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
    world.step(&mut w, &[Act::Right, Act::Confirm]);
    world.refused = Some("Not done: 300 ♥ more needed".into());
    let b = the_box_of(&world, &w);
    assert_eq!(b.refused, world.refused);
    assert_eq!(b.buttons[0].target, Target::Buy);
    // Without anything tried on it is all the box says.
    let first = Target::Choice { group: 0, at: 0 };
    world.step(&mut w, &[Act::Press(first)]);
    let b = the_box_of(&world, &w);
    assert_eq!(b.name, "Not done");
    assert_eq!(b.refused.as_deref(), Some("300 ♥ more needed"));
    // The frames.
    world.refused = None;
    world.step(&mut w, &[Act::OpenRow(RowId::Frame, None)]);
    let frames = |world: &World, w: &Workshop| {
        let v = view(world, w);
        let mut b = v.blocks.iter();
        b.any(|b| matches!(b, BlockView::Pictures { title, .. } if title == "Frame"))
    };
    assert!(!frames(&world, &w), "bought under New bike");
    world.undo = true;
    assert!(frames(&world, &w));
}

/// Regression (the list said *Not bought* about tyres that were paid for): a
/// page left before the account has answered – also in the very press – says
/// that the answer is awaited, then what it was; another page left meanwhile
/// changes nothing about it.
#[test]
fn a_page_left_before_the_answer_says_what_came_of_it() {
    let above = |world: &World, w: &Workshop| view(world, w).above;
    for refused in [false, true] {
        for at_once in [false, true] {
            let (mut world, mut w) = on(RowId::Wheels, None, 5000);
            world.undo = false;
            world.step(&mut w, &[Act::Right, Act::Confirm, Act::Action]);
            if at_once {
                let out = world.step(&mut w, &[Act::Press(Target::Yes), Act::Back]);
                assert_eq!(lines(out).len(), 1);
                world.waiting = true;
                world.step(&mut w, &[]);
            } else {
                assert_eq!(lines(world.step(&mut w, &[Act::Confirm])).len(), 1);
                world.waiting = true;
                world.step(&mut w, &[]);
                world.step(&mut w, &[Act::Back]);
            }
            assert_eq!(above(&world, &w), [order::WAITING]);
            assert!(view(&world, &w).above_plain);
            // Something else tried on meanwhile, and left.
            world.step(&mut w, &[Act::OpenRow(RowId::Saddle, None)]);
            world.step(&mut w, &[Act::Right, Act::Confirm, Act::Back]);
            assert_eq!(above(&world, &w), [order::WAITING]);
            world.waiting = false;
            let said = if refused {
                let why = "Not done: 300 ♥ more needed";
                world.refused = Some(why.into());
                why
            } else {
                world.offer = Some(("Bought the tyres".into(), false));
                "Bought the tyres"
            };
            world.step(&mut w, &[]);
            assert_eq!(above(&world, &w), [said]);
            assert_eq!(view(&world, &w).above_plain, !refused);
            // (The app drops it with the next press.)
            (world.refused, world.offer) = (None, None);
            world.step(&mut w, &[]);
            assert!(above(&world, &w).is_empty(), "{:?}", above(&world, &w));
        }
    }
    // Into the room: no *Not bought* there either.
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    world.undo = false;
    world.step(&mut w, &[Act::Right, Act::Confirm, Act::Action]);
    world.step(&mut w, &[Act::Press(Target::Yes), Act::Room]);
    world.waiting = true;
    world.step(&mut w, &[]);
    assert_eq!(w.caption, None);
}

/// Regression: *Undo* pressed by a finger or the keys, with no pointer that
/// moves away, left the part that was given back on the stand.
#[test]
fn undo_takes_the_part_off_the_stand() {
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    let look = |world: &World, w: &Workshop| world.with_ctx(w, |w, c| w.stand_look(c));
    let bare = look(&world, &w);
    world.step(&mut w, &[Act::Right, Act::Confirm, Act::Action]);
    assert_ne!(look(&world, &w), bare, "on its way");
    world.offer = Some(("Bought and fitted".into(), true));
    world.step(&mut w, &[Act::Press(Target::Undo)]);
    assert_eq!(look(&world, &w), bare);
}

/// A picture says *trying on* only for what is on the stand: not for a part
/// that does not fit the bike, nor for one whose sale is being asked.
#[test]
fn trying_on_is_said_only_of_what_is_on_the_stand() {
    let (mut world, _) = on(RowId::Wheels, None, 5000);
    let cat = ocw_assets::shipped::catalogue();
    let part = "wheels.road-carbon.mid";
    world.wallet.buy(cat, "Ann", "road-aero", part).unwrap();
    let id = world.wallet.get("Ann").unwrap().items[0].id;
    let word = |world: &World, w: &Workshop| {
        let Target::Choice { group, at } = named(world, w, &format!("item:{id}")) else {
            panic!("a picture")
        };
        let v = view(world, w);
        v.blocks
            .iter()
            .find_map(|b| match b {
                BlockView::Pictures {
                    group: g, cards, ..
                } if *g == group => cards.iter().find(|c| c.at == at).map(|c| c.word.clone()),
                _ => None,
            })
            .expect("its picture")
    };
    for (bike, tried) in [("road", "trying on"), ("gravel", "other bike")] {
        world.wallet.select("Ann", bike).unwrap();
        let mut w = world.open();
        world.step(&mut w, &[Act::OpenRow(RowId::MyBikes, None)]);
        let t = named(&world, &w, &format!("item:{id}"));
        world.step(&mut w, &[Act::Press(t)]);
        assert_eq!(word(&world, &w), tried, "{bike}");
        world.step(&mut w, &[Act::Press(Target::Sell)]);
        assert_eq!(word(&world, &w), "other bike", "{bike}: its sale is asked");
        world.step(&mut w, &[Act::Press(Target::No)]);
        assert_eq!(word(&world, &w), tried, "{bike}: kept");
    }
}

/// Regression (a purchase was paid twice): pressing on – *Yes*, *Buy* and
/// *Yes* in one frame, or *Buy* before the wait shows – opens no question that
/// outlives the wait, so nothing pays again when the account has answered.
#[test]
fn pressing_on_leaves_no_question_for_after_the_answer() {
    let (mut world, mut w) = on(RowId::Wheels, None, 5000);
    world.undo = false;
    let asks = |world: &World, w: &Workshop| {
        let b = view(world, w).buy;
        b.is_some_and(|b| b.buttons.iter().any(|b| b.target == Target::Yes))
    };
    world.step(&mut w, &[Act::Right, Act::Confirm, Act::Action]);
    assert!(asks(&world, &w));
    let on_and_on = [Target::Yes, Target::Buy, Target::Yes, Target::Buy].map(Act::Press);
    assert_eq!(lines(world.step(&mut w, &on_and_on)).len(), 1, "one line");
    assert!(!asks(&world, &w));
    // A question that was there as the wait began.
    world.step(&mut w, &[Act::Action]);
    assert!(asks(&world, &w));
    world.waiting = true;
    world.step(&mut w, &[]);
    world.waiting = false;
    assert!(!asks(&world, &w), "gone with the wait");
    assert!(world.step(&mut w, &[Act::Press(Target::Yes)]).is_empty());
}

/// A part of another bike: its picture says so, the box names the bike, a
/// press takes nothing, the button is *Move it here*.
#[test]
fn a_part_of_another_bike_moves_by_its_button() {
    let (mut world, _) = on(RowId::Wheels, None, 5000);
    let cat = ocw_assets::shipped::catalogue();
    let other = world.wallet.get("Ann").unwrap().bikes[1].id.clone();
    world
        .wallet
        .buy(cat, "Ann", &other, "tyres.road.performance")
        .unwrap();
    let mut w = world.open();
    world.step(&mut w, &[Act::OpenRow(RowId::Wheels, None)]);
    let t = named(&world, &w, "tyres.road.performance");
    assert!(world.step(&mut w, &[Act::Press(t)]).is_empty());
    let b = the_box_of(&world, &w);
    assert!(b.place.as_deref().unwrap().starts_with("Now on: "), "{b:?}");
    assert_eq!(b.buttons[0].label, "Move it here");
    let out = lines(world.step(&mut w, &[Act::Action]));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(
        out[0].contains("tyres") || out[0].contains("equip"),
        "{out:?}"
    );
}

/// A new bike is seen before it is paid: under the marker and tried on it
/// is on the stand, with the parts it comes with; the rider's own is back
/// when the page is left.
#[test]
fn a_new_bike_is_on_the_stand_before_it_is_bought() {
    let (world, mut w) = on(RowId::MyBikes, None, 20_000);
    let own = world.with_ctx(&w, |w, c| w.stand_look(c));
    assert!(world.with_ctx(&w, |w, c| w.new_on_stand(c)).is_none());
    let what = What::NewBike("frame.mtb.upper".into());
    w.page.as_mut().unwrap().tried = Some(what);
    let (profile, basic, _) = world.with_ctx(&w, |w, c| w.new_on_stand(c)).unwrap();
    assert_eq!(profile, ProfileId::Mountain);
    let cat = ocw_assets::shipped::catalogue();
    let f = cat.get("frame.mtb.upper").unwrap();
    assert!(basic.contains(&f.model), "{basic:?}");
    assert_eq!(world.with_ctx(&w, |w, c| w.stand_look(c)).0, basic);
    w.page.as_mut().unwrap().full_build = true;
    let full = world.with_ctx(&w, |w, c| w.new_on_stand(c)).unwrap().1;
    for p in crate::workshop::bench::complete_build(cat, f) {
        assert!(full.contains(&p.model), "{}: {full:?}", p.id);
    }
    // The question's button is half as wide: a short verb and the price.
    w.page.as_mut().unwrap().full_build = false;
    world.step(&mut w, &[Act::Action]);
    let b = the_box_of(&world, &w);
    assert_eq!(b.buttons[0].label, "Buy · 2,699 ♥");
    world.step(&mut w, &[Act::Back, Act::Back]);
    assert_eq!(world.with_ctx(&w, |w, c| w.stand_look(c)), own);
}

/// A free choice and a colour are on at once: one press, one line, and the
/// marker's colour shows before.
#[test]
fn colours_and_free_choices_are_put_on_by_the_press() {
    let (world, mut w) = on(RowId::Frame, Some(GroupId::Paint), 0);
    let worn = world.with_ctx(&w, |w, c| w.stand_look(c));
    world.step(&mut w, &[Act::Right]);
    assert_ne!(world.with_ctx(&w, |w, c| w.stand_look(c)), worn, "shown");
    let out = lines(world.step(&mut w, &[Act::Confirm]));
    assert!(out[0].starts_with("workshop.paint "), "{out:?}");
    let (world, mut w) = on(RowId::Beard, Some(GroupId::Char(CharSlot::Beard)), 0);
    let t = Target::Choice {
        group: index(RowId::Beard, GroupId::Char(CharSlot::Beard)),
        at: 3,
    };
    assert!(world.step(&mut w, &[Act::Hover(Some(t))]).is_empty());
    let shown = world.with_ctx(&w, |w, c| w.rider_look(c).0.character.beard);
    assert_eq!(shown, 3);
    let out = lines(world.step(&mut w, &[Act::Press(t)]));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("character --beard"), "{out:?}");
}

/// `out` is the one line that keeps race number `n`.
fn is_number(out: &[String], n: u16) -> bool {
    matches!(out, [l] if l.starts_with("kit.design ") && l.contains(&format!("--number {n} ")))
}

/// The race number: digits, the eraser, none, more digits than fit; kept by
/// Enter, or when it rests; Back forgets one half typed. Held ← / → runs,
/// by tens after a while, and stops at the ends.
#[test]
fn the_race_number_is_typed_stepped_and_held() {
    let (world, mut w) = on(RowId::Jersey, Some(GroupId::Number), 0);
    let group = index(RowId::Jersey, GroupId::Number);
    assert_eq!(mark(&w), Target::Value(group));
    let n = |w: &Workshop| world.with_ctx(w, |w, c| w.rider_look(c).0.design.number);
    let out = world.step(
        &mut w,
        &[Act::Digit(4), Act::Digit(2), Act::Digit(7), Act::Digit(9)],
    );
    assert!(out.is_empty());
    assert_eq!(n(&w), 427);
    world.step(&mut w, &[Act::Erase]);
    assert_eq!(n(&w), 42);
    let out = lines(world.step(&mut w, &[Act::Confirm]));
    assert!(is_number(&out, 42), "{out:?}");
    // Rested.
    world.step(&mut w, &[Act::Right]);
    let out = lines(world.settle(&mut w));
    // (The world of this test keeps nothing: none is on.)
    assert!(is_number(&out, 1), "{out:?}");
    // Half typed and Back: nothing, and the page is still open.
    world.step(&mut w, &[Act::Digit(5)]);
    assert!(world.step(&mut w, &[Act::Back]).is_empty());
    assert_eq!(n(&w), 0);
    assert_eq!(view(&world, &w).title.as_deref(), Some("Jersey"));
    world.step(&mut w, &[Act::Press(Target::Value(group)), Act::Digit(7)]);
    assert!(world.step(&mut w, &[Act::Press(Target::Back)]).is_empty());
    assert_eq!(
        (n(&w), view(&world, &w).buy),
        (0, None),
        "the keys' Back too"
    );
    // Held.
    let hold = |dir, tens| Act::Hold(super::super::input::HoldStep { dir, tens });
    world.step(&mut w, &[hold(1, false), hold(1, true), hold(1, true)]);
    assert_eq!(n(&w), 20);
    world.step(&mut w, &[hold(-1, true), hold(-1, true), hold(-1, true)]);
    assert_eq!(n(&w), 0, "stops at none");
    // The on-screen keys: until OK, however long it takes.
    world.step(&mut w, &[Act::NumberOk]);
    world.step(&mut w, &[Act::Press(Target::Value(group))]);
    assert!(the_box_of(&world, &w).keys);
    let key = |k| Act::Press(Target::Key(k));
    world.step(&mut w, &[key(NumberKey::Digit(8))]);
    assert!(world.settle(&mut w).is_empty());
    let out = lines(world.step(&mut w, &[key(NumberKey::Ok)]));
    assert!(is_number(&out, 8), "{out:?}");
    assert!(view(&world, &w).buy.is_none());
}

/// The marker reaches every target of every page with the arrows alone, in
/// both window shapes; ‹ › turn the sheets, and every choice is on one.
#[test]
fn the_arrows_reach_everything() {
    for size in [
        Vec2::new(1280.0, 720.0),
        Vec2::new(390.0, 844.0),
        Vec2::new(844.0, 390.0),
    ] {
        for row in Tab::ALL.into_iter().flat_map(|t| t.rows(answers())) {
            if row.opens().is_some() {
                continue;
            }
            let (mut world, mut w) = on(*row, None, 0);
            world.size = size;
            world.step(&mut w, &[Act::Press(Target::More)]);
            // Breadth first over the marker's places.
            let v = view(&world, &w);
            let mut want: Vec<Target> = (page_lines(&v).into_iter().flatten())
                .filter(|t| {
                    matches!(
                        t,
                        Target::Choice { .. } | Target::Value(_) | Target::Field(_)
                    )
                })
                .collect();
            // (What the marker knows is what can be pressed.)
            let names: Vec<_> = want.iter().map(|t| t.name()).collect();
            for (n, _) in v.targets() {
                if ["choice:", "value:"].iter().any(|k| n.starts_with(k)) {
                    assert!(names.contains(&n), "{row:?}: {n}");
                }
            }
            // (On the bike: beside the list, or on a phone over the scene.)
            want.extend(v.extra.iter().map(|b| b.target));
            let mut seen = vec![mark(&w)];
            let mut open = seen.clone();
            while let Some(at) = open.pop() {
                for a in [Act::Up, Act::Down, Act::Left, Act::Right] {
                    if matches!(at, Target::Value(_)) && matches!(a, Act::Left | Act::Right) {
                        continue; // changes the value
                    }
                    w.page.as_mut().unwrap().mark = at;
                    let sheets = w.page.as_ref().unwrap().sheets.clone();
                    world.step(&mut w, &[a]);
                    let m = mark(&w);
                    w.page.as_mut().unwrap().sheets = sheets;
                    if !seen.contains(&m) {
                        seen.push(m);
                        open.push(m);
                    }
                }
            }
            for t in want {
                assert!(seen.contains(&t), "{row:?} {size}: {t:?} of {seen:?}");
            }
        }
    }
}

/// Every choice of the hair is on one of its sheets, and turning them goes
/// round.
#[test]
fn the_sheets_hold_every_style() {
    let (mut world, mut w) = on(RowId::Hair, None, 0);
    world.size = Vec2::new(390.0, 844.0);
    let sheet = |world: &World, w: &Workshop| {
        view(world, w)
            .blocks
            .into_iter()
            .find_map(|b| match b {
                BlockView::Pictures {
                    cards,
                    sheet,
                    group,
                    ..
                } => Some((group, sheet, cards)),
                _ => None,
            })
            .unwrap()
    };
    let (group, (_, of), _) = sheet(&world, &w);
    assert!(of > 2, "{of}");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..of {
        let (_, _, cards) = sheet(&world, &w);
        seen.extend(cards.iter().map(|c| c.at));
        world.step(&mut w, &[Act::Press(Target::Sheet { group, by: 1 })]);
    }
    assert_eq!(seen.len(), ocw_core::character::HAIR_STYLES.len());
    assert_eq!(sheet(&world, &w).1.0, 1, "round");
}

/// The list by the arrows, on every window: the tabs, *Room* over the scene,
/// every row and the buttons at its bottom; from the first row up it is the
/// open tab.
#[test]
fn the_arrows_reach_the_whole_list() {
    for (t, tab) in Tab::ALL.into_iter().enumerate() {
        let world = World::new();
        let mut w = world.open();
        w.at_panel(tab, &world.layout);
        world.settle(&mut w);
        assert_eq!(mark(&w), Target::Row(0));
        world.step(&mut w, &[Act::Up]);
        assert_eq!(mark(&w), Target::Tab(t));
        for _ in t..3 {
            world.step(&mut w, &[Act::Right]);
        }
        assert_eq!(mark(&w), Target::Room);
        // An arrow past the end presses nothing.
        world.step(&mut w, &[Act::Right]);
        assert_eq!(mark(&w), Target::Room);
        let v = view(&world, &w);
        for i in 0..v.list.len() {
            world.step(&mut w, &[Act::Down]);
            assert_eq!(mark(&w), Target::Row(i));
        }
        world.step(&mut w, &[Act::Down]);
        assert_eq!(mark(&w), Target::GoRide);
        if v.extra.is_some() {
            world.step(&mut w, &[Act::Left]);
            assert_eq!(mark(&w), Target::OnBike, "{tab:?}");
            world.step(&mut w, &[Act::Right]);
            assert_eq!(mark(&w), Target::GoRide);
        }
        assert!(world.step(&mut w, &[Act::Right]).is_empty());
        assert_eq!(mark(&w), Target::GoRide);
    }
}
