//! The workshop app headless (spec 11.4; 14 Phase 4, 4Q *Tests*): it
//! starts into the workshop and the dressing room, signed out with the
//! page's storage and signed in with the account's workshop; a purchase
//! and a kit change reach the storage (signed out) or the account (signed
//! in) – through the app's console lines and menu, the layer the rider
//! uses. The browser test (`scripts/test-workshop-web.py`) runs the same
//! in headless Chromium against the fake issuer.

use bevy::input::touch::TouchInput;
use bevy::time::TimeUpdateStrategy;
use ocw_account_api::workshop::{
    Action, Garage as AccountGarage, WorkshopState as AccountWorkshop,
};
use ocw_assets::parts::Part;
use ocw_client::account::AccountState;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
use ocw_ui::browser::account::{AccountStart, WebAccount};
use ocw_ui::browser::storage::{LEDGER_KEY, PageStorage, RIDERS_KEY, WORKSHOP_KEY};
use ocw_ui::browser::workshop::WebWorkshop;
use ocw_ui::workshop::WorkshopState;

use super::*;

const ISSUER: &str = "https://accounts.example.org/id";

/// The app without a window or renderer over `storage`.
fn app_on(storage: &PageStorage, open: Open) -> App {
    app_back(storage, open, ReturnTo::default())
}

/// The same, opened from the account page with `return=` checked.
fn app_back(storage: &PageStorage, open: Open, back: ReturnTo) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ))
        .add_message::<TouchInput>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .insert_resource(AccountStart {
            issuer: Some(ISSUER.into()),
            ..AccountStart::default()
        })
        .add_plugins(WorkshopAppPlugin {
            open,
            storage: storage.clone(),
            back,
        });
    app
}

fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

fn run(app: &mut App, line: &str) -> String {
    let before = app.world().resource::<ConsoleState>().log().len();
    app.world_mut().resource_mut::<ConsoleState>().queue(line);
    frames(app, 3);
    // (A long log is trimmed at its start.)
    let log = app.world().resource::<ConsoleState>().log();
    log[before.min(log.len())..].join("\n")
}

fn state_of(app: &App) -> serde_json::Value {
    state(app.world())
}

/// The cheapest priced part (`kit`: kit item) that fits the active bike.
fn cheapest(app: &App, kit: bool) -> &'static Part {
    let rider = ocw_ui::profiles::local_rider(app.world());
    let ws = app.world().resource::<WorkshopState>();
    let g = ws.wallet.get(&rider.name).expect("a garage");
    super::cheapest(g, kit).expect("a priced part")
}

#[test]
fn the_query_and_the_page_config() {
    assert_eq!(parse_query("").0.open, Open::Workshop);
    assert_eq!(parse_query("?open=mirror").0.open, Open::Mirror);
    assert_eq!(
        parse_query("open=dressing-room&auth=off").0.open,
        Open::Mirror
    );
    let (o, w) = parse_query("open=ride");
    assert_eq!((o.open, w.len()), (Open::Workshop, 1));
    // config.json's `signin`, as the browser app reads it.
    assert_eq!(
        page_signin("").as_deref(),
        Some(ocw_client::public::PUBLIC_ACCOUNT_SERVER)
    );
    assert_eq!(page_signin(r#"{"signin": ""}"#), None);
    assert_eq!(
        page_signin(r#"{"signin": "http://127.0.0.1:8480/"}"#).as_deref(),
        Some("http://127.0.0.1:8480")
    );
}

/// The page opens straight into the workshop – no world, no ride – with a
/// local rider (a made-up name) and the start hearts; `open=mirror` into
/// the dressing room.
#[test]
fn the_app_starts_into_the_workshop_and_the_dressing_room() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 10);
    let s = state_of(&app);
    assert_eq!(s["open"], true, "{s}");
    assert_eq!(s["view"], "List(Bike)", "{s}");
    assert_eq!(s["page"]["tab"], "Bike", "{s}");
    assert!(s["signed_in"].is_null());
    assert_eq!(s["wallet"]["account"], false);
    assert_eq!(s["wallet"]["balance"], 1000, "{s}");
    let name = s["rider"]["name"].as_str().unwrap().to_owned();
    assert!(ocw_core::name::check(&name).is_ok(), "{name}");
    assert_eq!(s["menu"]["open"], false);
    // No ride behind it: nothing of the game's world or server.
    assert!(ocw_ui::client(app.world()).is_none());
    assert!(!app.world().contains_resource::<ocw_render::RideView>());

    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    let s = state_of(&app);
    assert_eq!(
        s["view"], "List(Body)",
        "the rider in the dressing room: {s}"
    );
    assert_eq!(s["page"]["tab"], "Clothes", "{s}");
    // The same rider as before (kept in the page's storage).
    assert_eq!(s["rider"]["name"], name.as_str());
}

/// Signed out, a purchase and a kit change are kept in the page's storage:
/// a reload of the page has them.
#[test]
fn signed_out_a_purchase_and_a_kit_change_reach_the_storage() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 10);
    let part = cheapest(&app, false);
    let out = run(&mut app, &format!("workshop.buy {}", part.id));
    assert!(out.contains("bought"), "{out}");
    let kit = cheapest(&app, true);
    let out = run(&mut app, &format!("workshop.buy {}", kit.id));
    assert!(out.contains("bought"), "{out}");
    let out = run(&mut app, "kit.design --jersey #C62828 --pattern stripes");
    assert!(!out.contains("error"), "{out}");
    let s = state_of(&app);
    let balance = 1000 - i64::from(part.hearts) - i64::from(kit.hearts);
    assert_eq!(s["wallet"]["balance"], balance, "{s}");
    for key in [WORKSHOP_KEY, LEDGER_KEY, RIDERS_KEY] {
        assert!(storage.0.get(key).is_some(), "{key} kept");
    }
    // The page again: the same rider, garage, balance and jersey.
    let mut again = app_on(&storage, Open::Workshop);
    frames(&mut again, 10);
    let t = state_of(&again);
    assert_eq!(t["rider"]["name"], s["rider"]["name"]);
    assert_eq!(t["wallet"]["balance"], balance, "{t}");
    assert_eq!(t["wallet"]["parts"], s["wallet"]["parts"]);
    assert!(
        t["wallet"]["kit"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == kit.id.as_str()),
        "{t}"
    );
    let look = ocw_ui::profiles::local_rider(again.world()).look();
    assert_eq!(look.jersey, ocw_core::Rgb(0xC62828));
}

fn sign_in(app: &mut App, account: &str, name: &str) {
    let mut a = app.world_mut().resource_mut::<WebAccount>();
    a.session = Some(ocw_auth::client::Session {
        issuer: ISSUER.into(),
        client_id: ocw_auth::CLIENT_WEB.into(),
        access_token: "token".into(),
        access_expires_at: i64::MAX / 2,
        refresh_token: None,
        account_id: account.into(),
        name: name.into(),
        providers: vec!["google".into()],
    });
    a.state = AccountState::SignedIn {
        name: name.into(),
        providers: vec![ocw_auth::Provider::Google],
    };
}

/// The account's workshop as the backend answers it (3600 hearts, the
/// starter garage).
fn resync(app: &mut App) {
    let ws = app.world().resource::<WebWorkshop>().clone();
    ws.lock().synced_ok(
        AccountWorkshop {
            account: "acc-ada".into(),
            hearts: 3600,
            garage: AccountGarage::starter("Ada Rider"),
            ledger: vec![],
            at: 5,
        },
        5,
    );
}

/// Signed in, the workshop is the account's: its balance and garage, a
/// purchase goes to the account as an action (never booked locally), a
/// kit change goes up with the account's rider; signed out again, the
/// local rider and wallet are back unchanged.
#[test]
fn signed_in_a_purchase_and_a_kit_change_reach_the_account() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 10);
    let local = state_of(&app);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    resync(&mut app);
    app.world()
        .resource::<WebWorkshop>()
        .lock()
        .rider_arrived(None);
    frames(&mut app, 10);
    let s = state_of(&app);
    assert_eq!(s["signed_in"], "Ada Rider", "{s}");
    assert_eq!(s["wallet"]["account"], true, "{s}");
    assert_eq!(s["wallet"]["balance"], 3600, "{s}");
    // The account had no rider: the page's rider goes up first (natively
    // the put "fails" and leaves the workshop offline: synced again).
    for _ in 0..300 {
        app.update();
        let ws = app.world().resource::<WebWorkshop>().clone();
        let mut i = ws.lock();
        if let Some(mut d) = i.rider_put.take() {
            // The backend keeps it: the account's rider, revision 1.
            d.revision = 1;
            i.rider_came(Some(d), ocw_ui::profiles::Arrival::Saved);
            break;
        }
    }
    frames(&mut app, 5);
    resync(&mut app);
    let part = cheapest(&app, false);
    let out = run(&mut app, &format!("workshop.buy {}", part.id));
    let sent = app.world().resource::<WebWorkshop>().lock().sent.clone();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::BuyPart { part: p, .. } if *p == part.id)),
        "{out}: {sent:?}"
    );
    // The jersey: the account's rider goes up after its delay.
    // (Natively nobody answers: the purchase is still on its way, and the
    // rider goes up beside it.)
    resync(&mut app);
    run(&mut app, "kit.design --jersey #2E7D32");
    let mut put = None;
    for _ in 0..300 {
        app.update();
        if let Some(d) = app
            .world()
            .resource::<WebWorkshop>()
            .lock()
            .rider_put
            .take()
        {
            put = Some(d);
            break;
        }
    }
    let put = put.expect("the rider went to the account");
    // The account had no rider: it took the page's (its name).
    assert_eq!(put.name, local["rider"]["name"].as_str().unwrap());
    let rider: ocw_client::riders::Rider = serde_json::from_value(put.rider).unwrap();
    assert_eq!(rider.look().jersey, ocw_core::Rgb(0x2E7D32));
    // Nothing of it in the page's local wallet.
    assert_eq!(state(app.world())["wallet"]["account"], true);
    // Signed out: the local rider and the local wallet as they were.
    {
        let mut a = app.world_mut().resource_mut::<WebAccount>();
        a.session = None;
        a.state = AccountState::SignedOut;
    }
    frames(&mut app, 10);
    let t = state_of(&app);
    assert_eq!(t["rider"]["name"], local["rider"]["name"], "{t}");
    assert_eq!(t["wallet"]["account"], false);
    assert_eq!(t["wallet"]["balance"], 1000);
}

/// The open panel as it is drawn.
fn panel(app: &App) -> ocw_render::workshop_page::PageView {
    let view = app.world().resource::<ocw_render::workshop::WorkshopView>();
    view.page.clone().expect("the panel")
}

/// Presses on the panel, all in one frame.
fn press_all(app: &mut App, targets: &[ocw_render::workshop_page::Target]) {
    let events = targets
        .iter()
        .map(|t| ocw_render::workshop::WorkshopPointerEvent::Page(*t));
    app.world_mut()
        .resource_mut::<ocw_render::workshop::WorkshopPointer>()
        .0
        .extend(events);
    // (The next press is another decision.)
    frames(app, 30);
}

/// Signed in at the glasses' page, a pair tried on and *Buy* pressed: the
/// question is open.
fn asks_for_glasses(storage: &PageStorage) -> App {
    use ocw_render::workshop_page::{BlockView, Target, Tone};
    let mut app = app_on(storage, Open::Mirror);
    frames(&mut app, 60);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    resync(&mut app);
    frames(&mut app, 5);
    run(&mut app, "workshop.page glasses");
    frames(&mut app, 60);
    resync(&mut app);
    frames(&mut app, 3);
    let pair = panel(&app).blocks.iter().find_map(|b| match b {
        BlockView::Pictures { group, cards, .. } => cards
            .iter()
            .find(|c| c.tone == Tone::Price)
            .map(|c| Target::Choice {
                group: *group,
                at: c.at,
            }),
        _ => None,
    });
    press_all(&mut app, &[pair.expect("a pair for hearts")]);
    press_all(&mut app, &[Target::Buy]);
    assert!(asks(&app), "{:?}", panel(&app).buy);
    app
}

/// Whether a question is open.
fn asks(app: &App) -> bool {
    use ocw_render::workshop_page::Target;
    let b = panel(app).buy;
    b.is_some_and(|b| b.buttons.iter().any(|b| b.target == Target::Yes))
}

/// The account's answer to the purchase on its way.
fn answered(app: &mut App, result: Result<(), &str>) {
    let ws = app.world().resource::<WebWorkshop>().clone();
    let result = match result {
        Ok(()) => Ok(ocw_account_api::workshop::ActionAnswer {
            message: "Bought the glasses".into(),
            hearts: 3560,
            garage: AccountGarage::starter("Ada Rider"),
            item: None,
            bike: None,
            paid: 40,
            refund: 0,
            fitted: vec![],
        }),
        Err(why) => Err((false, why.to_string())),
    };
    let key = ws.lock().keys.last().unwrap().clone();
    ws.lock().acted("acc-ada", &key, result, 6);
    frames(app, 3);
}

fn bought(app: &App) -> usize {
    let ws = app.world().resource::<WebWorkshop>().lock();
    let buys = |a: &&Action| matches!(a, Action::BuyPart { .. });
    ws.sent.iter().filter(buys).count()
}

/// Regression (signed in, pressing on paid twice): while the account has not
/// answered a purchase, the same buttons again – *Yes*, *Buy* – send no
/// second one, and no question is left open that the next press after the
/// answer would pay for.
#[test]
fn signed_in_pressing_on_never_pays_twice() {
    use ocw_render::workshop_page::Target::{Buy, Yes};
    let mut app = asks_for_glasses(&PageStorage::memory());
    // *Yes* and at once *Buy* again, before the wait shows.
    press_all(&mut app, &[Yes, Buy, Yes]);
    assert_eq!(bought(&app), 1);
    assert!(
        !asks(&app),
        "the question is open while the account answers"
    );
    for t in [Buy, Yes, Buy] {
        press_all(&mut app, &[t]);
    }
    assert_eq!(bought(&app), 1, "paid twice before the answer");
    answered(&mut app, Ok(()));
    assert!(!asks(&app), "a question from before the answer is open");
    // Answered: the shop is open again.
    press_all(&mut app, &[Buy]);
    assert!(asks(&app), "nothing to buy after the answer");
}

/// Choose another pair of wheels, sell the spare pair or repair the one
/// damaged wheel using the same buttons as the rider.
fn press(app: &mut App, button: &str) -> bool {
    use ocw_render::workshop_page::{BlockView, Target};
    // Keep selecting the same part even when the previous attempt left
    // it marked as tried on instead of showing the price.
    let catalogue = ocw_assets::shipped::catalogue();
    let buy = catalogue.get("wheels.road-alloy.mid").unwrap().short_name();
    let spare = catalogue
        .get("wheels.road-alloy.entry")
        .unwrap()
        .short_name();
    let target = panel(app).blocks.into_iter().find_map(|block| match block {
        BlockView::Buttons(buttons) if button == "Repair" => buttons
            .into_iter()
            .find(|b| matches!(b.target, Target::Repair { .. }))
            .map(|b| b.target),
        BlockView::Pictures { group, cards, .. } => cards
            .into_iter()
            .find(|c| match button {
                "Buy" => c.name == buy,
                "Sell" => c.name == spare,
                _ => false,
            })
            .map(|c| Target::Choice { group, at: c.at }),
        _ => None,
    });
    let Some(target) = target else {
        return false;
    };
    press_all(app, &[target]);
    if button != "Repair" {
        press_all(
            app,
            &[if button == "Buy" {
                Target::Buy
            } else {
                Target::Sell
            }],
        );
        if !asks(app) {
            return false;
        }
        press_all(app, &[Target::Yes]);
    }
    true
}

/// Signed in at the road bike's wheels: an entry-level pair on the wall
/// besides the bike's own, the front wheel damaged. The account's state.
fn at_the_wheels(button: &str) -> (App, WebWorkshop, AccountWorkshop) {
    let mut app = app_on(&PageStorage::memory(), Open::Workshop);
    frames(&mut app, 60);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    let ws = app.world().resource::<WebWorkshop>().clone();
    // No rider goes up in between (natively it "fails").
    ws.lock().rider_busy = true;
    let mut garage = AccountGarage::starter("Ada Rider");
    let road = garage.bikes.iter_mut().find(|b| b.profile == "road");
    let road = road.unwrap();
    road.condition.insert("front_wheel".into(), 600);
    garage.active = road.id.clone();
    garage.items.push(ocw_account_api::workshop::Item {
        id: 1,
        part: "wheels.road-alloy.entry".into(),
        paid: 40,
        bought: "2026-12-01".into(),
        ridden_m: 0.0,
        with: None,
    });
    garage.next_item = 2;
    let state = AccountWorkshop {
        account: "acc-ada".into(),
        hearts: 3600,
        garage,
        ledger: vec![],
        at: 5,
    };
    let page = if button == "Buy" {
        "wheels"
    } else {
        "my-bikes"
    };
    // As on the glasses page, let the initial sign-in finish before
    // opening the part page. Opening the garage refreshes it once more.
    ws.lock().synced_ok(state.clone(), 5);
    frames(&mut app, 5);
    run(&mut app, &format!("workshop.page {page}"));
    frames(&mut app, 60);
    ws.lock().synced_ok(state.clone(), 5);
    frames(&mut app, 3);
    (app, ws, state)
}

/// Regression (signed in, paid twice): no answer to a purchase, a sale or a
/// repair. The page asks again with the same key; it gives up, the garage
/// fetched then does not show it, and the same button is the same request.
/// Answered or refused, the button is another one.
#[test]
fn signed_in_a_lost_answer_never_pays_twice() {
    for button in ["Buy", "Sell", "Repair"] {
        let (mut app, ws, before) = at_the_wheels(button);
        let press_button = |app: &mut App| {
            assert!(
                press(app, button),
                "nothing to press: {button} on {}",
                state_of(app)["page"]
            );
        };
        press_button(&mut app);
        for _ in 0..600 {
            app.update();
            if !ws.lock().acting {
                continue;
            }
            let key = ws.lock().keys.last().unwrap().clone();
            ws.lock()
                .acted("acc-ada", &key, Err((true, "down".into())), 6);
        }
        assert_eq!(ws.lock().keys.len(), 3, "{button}: asked again twice");
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("No answer from your account"), "{log}");
        // Read-only until the garage is there; it does not show it yet.
        press(&mut app, button);
        assert_eq!(ws.lock().keys.len(), 3, "{button}: sent while offline");
        ws.lock().synced_ok(before.clone(), 7);
        frames(&mut app, 3);
        press_button(&mut app);
        let (keys, sent) = {
            let i = ws.lock();
            (i.keys.clone(), i.sent.clone())
        };
        assert_eq!(keys.len(), 4, "{button}");
        assert!(keys.iter().all(|k| *k == keys[0]), "{button}: {keys:?}");
        assert!(sent.iter().all(|a| *a == sent[0]), "{button}: {sent:?}");
        // Refused: the next one is new; so is the one after an answer
        // (another pair, the next damage).
        let key = ws.lock().keys.last().unwrap().clone();
        ws.lock()
            .acted("acc-ada", &key, Err((false, "closed".into())), 8);
        frames(&mut app, 3);
        press_button(&mut app);
        let answer = ocw_account_api::workshop::ActionAnswer {
            message: "Done".into(),
            hearts: 3500,
            garage: before.garage.clone(),
            item: None,
            bike: None,
            paid: 100,
            refund: 0,
            fitted: vec![],
        };
        let key = ws.lock().keys.last().unwrap().clone();
        ws.lock().acted("acc-ada", &key, Ok(answer), 9);
        frames(&mut app, 3);
        assert_eq!(state_of(&app)["wallet"]["balance"], 3500, "{button}");
        press_button(&mut app);
        let keys = ws.lock().keys.clone();
        assert_eq!(keys.len(), 6, "{button}");
        assert!(
            keys[4] != keys[0] && keys[5] != keys[4] && keys[5] != keys[0],
            "{button}: {keys:?}"
        );
    }
}

/// Regression (in the browser's app too): the page left before the account
/// has answered never says *Not bought*; the list says what it was.
#[test]
fn signed_in_a_page_left_early_says_what_the_account_answered() {
    use ocw_render::workshop_page::Target::{Back, Yes};
    for refused in [false, true] {
        let mut app = asks_for_glasses(&PageStorage::memory());
        press_all(&mut app, &[Yes]);
        press_all(&mut app, &[Back]);
        let p = panel(&app);
        assert_eq!(p.title, None, "the list");
        assert_eq!(p.above, [ocw_ui::workshop::order::WAITING]);
        let why = "The workshop is closed.";
        answered(&mut app, if refused { Err(why) } else { Ok(()) });
        let above = panel(&app).above;
        assert_eq!(above.len(), 1, "{above:?}");
        let want = if refused {
            format!("Not done: {why}")
        } else {
            "Bought the glasses".into()
        };
        assert!(above[0].starts_with(&want), "{above:?}");
        assert_eq!(bought(&app), 1);
    }
}

/// Regression: a bike chosen by other means than its picture (the console, or
/// the account's garage read again) is on the stand – the one the ride takes.
#[test]
fn signed_in_the_stand_follows_the_accounts_garage() {
    let mut app = asks_for_glasses(&PageStorage::memory());
    let active = |app: &App| {
        let rider = ocw_ui::profiles::local_rider(app.world());
        let s = app.world().resource::<WorkshopState>();
        s.wallet.get(&rider.name).unwrap().active.clone()
    };
    let on_stand = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        let w = s.scene.as_ref().expect("the scene");
        w.bikes[w.stand].clone()
    };
    let mut garage = AccountGarage::starter("Ada Rider");
    garage.active = garage
        .bikes
        .iter()
        .map(|b| b.id.clone())
        .find(|b| *b != active(&app))
        .unwrap();
    let ws = app.world().resource::<WebWorkshop>().clone();
    ws.lock().synced_ok(
        AccountWorkshop {
            account: "acc-ada".into(),
            hearts: 3600,
            garage: garage.clone(),
            ledger: vec![],
            at: 9,
        },
        9,
    );
    frames(&mut app, 3);
    assert_eq!(active(&app), garage.active);
    assert_eq!(on_stand(&app), garage.active);
}

/// The menu (Esc, or the scene left): the workshop app's own pages; the
/// Riders page and its commands work here (the browser app has none) and
/// choosing a rider applies at once.
#[test]
fn the_menu_has_the_workshop_apps_pages_and_the_riders() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 10);
    run(&mut app, "workshop close");
    frames(&mut app, EMPTY_FRAMES as usize + 5);
    let s = state_of(&app);
    assert_eq!(s["menu"]["open"], true, "back to the menu: {s}");
    assert_eq!(
        s["menu"]["items"],
        serde_json::json!(["Workshop", "Dressing room", "Riders", "Settings"])
    );
    let first = s["rider"]["name"].as_str().unwrap().to_owned();
    let out = run(&mut app, "riders.add \"Bea Climber\" --weight 58");
    assert!(out.contains("added Bea Climber"), "{out}");
    let out = run(&mut app, "riders.select \"Bea Climber\"");
    assert!(!out.contains("next start"), "{out}");
    frames(&mut app, 3);
    let s = state_of(&app);
    assert_eq!(s["rider"]["name"], "Bea Climber", "{s}");
    assert_eq!(s["riders"], serde_json::json!([first, "Bea Climber"]));
    // Her own garage with the start hearts.
    run(&mut app, "menu close");
    run(&mut app, "workshop open");
    frames(&mut app, 5);
    assert_eq!(state_of(&app)["wallet"]["balance"], 1000);
    // Kept for the next visit.
    let mut again = app_on(&storage, Open::Workshop);
    frames(&mut again, 5);
    assert_eq!(state_of(&again)["rider"]["name"], "Bea Climber");
}

/// Go Ride! at the list's bottom, and in the room on its exit door (where
/// the door is in the picture, else at the left edge; never in the top left
/// corner, where the account page's back button is), asks the page to open
/// the ride app in this tab – the app has no ride of its own (4Q; the user,
/// 2026-12-07).
#[test]
fn go_ride_opens_the_ride_app_from_the_list_and_the_door() {
    use ocw_ui::workshop::PageNavigation;
    use ocw_ui::workshop::input::Act;
    use ocw_ui::workshop::model::go_ride_point;

    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 200);
    app.world_mut()
        .resource_mut::<ocw_render::workshop::WorkshopPointer>()
        .0
        .push(ocw_render::workshop::WorkshopPointerEvent::Page(
            ocw_render::workshop_page::Target::GoRide,
        ));
    frames(&mut app, 3);
    let mut page = app.world_mut().resource_mut::<PageNavigation>();
    assert_eq!(page.0.take().as_deref(), Some("../"), "the list's button");
    run(&mut app, "workshop room");
    frames(&mut app, 100);
    let size = bevy::math::Vec2::new(1280.0, 720.0);
    let at = {
        let ws = app.world().resource::<WorkshopState>();
        let scene = ws.scene.as_ref().expect("the workshop is open");
        assert!(scene.shows_go_ride(), "the workshop app has a Go Ride");
        let layout = ocw_assets::workshop::layout(scene.bikes.len());
        let at = go_ride_point(&scene.pose(&layout), &layout, size);
        // Not the overlay slot of the back button (top left corner).
        assert!(at.x > 250.0 || at.y > 150.0, "not in the corner: {at:?}");
        at
    };
    assert_eq!(app.world().resource::<PageNavigation>().0, None);
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .queued
        .push(Act::Activate(at));
    frames(&mut app, 3);
    assert_eq!(
        app.world().resource::<PageNavigation>().0.as_deref(),
        Some("../"),
        "a tap on the door asks for the ride app"
    );
    // The scene stays (the page is leaving): no empty menu flash.
    assert!(state_of(&app)["open"] == true);
}

/// The jersey designer and the mirror draw the colour `kit.design --jersey`
/// set, not the designer's default pink (#FF1472).
#[test]
fn the_designer_and_the_mirror_draw_the_jersey_colour_set() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    let drawn = |app: &App| {
        app.world()
            .resource::<ocw_render::workshop::WorkshopView>()
            .rider
            .as_ref()
            .map(|r| r.look.jersey)
    };
    let out = run(&mut app, "kit.design --jersey #1565C0 --pattern stripes");
    assert!(!out.contains("error"), "{out}");
    frames(&mut app, 10);
    assert_eq!(drawn(&app), Some(ocw_core::Rgb(0x1565C0)), "the mirror");
    run(&mut app, "workshop.dress torso jersey-designs");
    frames(&mut app, 10);
    assert_eq!(drawn(&app), Some(ocw_core::Rgb(0x1565C0)), "the designs");
    run(&mut app, "workshop.dress torso jersey");
    frames(&mut app, 10);
    assert_eq!(drawn(&app), Some(ocw_core::Rgb(0x1565C0)), "the designer");
}

/// The jersey designs' colour row names and selects the colour `kit.design`
/// set when it is not on the palette (it showed the standard #FF1472).
#[test]
fn the_colour_row_shows_a_custom_jersey_colour() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    run(&mut app, "kit.design --jersey #1565C0 --pattern stripes");
    run(&mut app, "workshop.dress torso jersey-designs");
    frames(&mut app, 10);
    let own = ocw_core::Rgb(0x1565C0);
    let view = app.world().resource::<ocw_render::workshop::WorkshopView>();
    // It has a square of its own beside the standard ones, and is on.
    use ocw_render::workshop_page::BlockView;
    let page = view.page.as_ref().expect("the jersey's page");
    let on = page.blocks.iter().find_map(|b| match b {
        BlockView::Colours {
            squares, fields, ..
        } => Some((
            squares.iter().find(|q| q.on)?.colour,
            fields.iter().find(|f| f.on)?.clone(),
        )),
        _ => None,
    });
    let (square, field) = on.expect("the jersey's colours");
    assert_eq!((square, field.colour), (own, own));
    assert!(!ocw_core::bike::PALETTE.contains(&own));
}

/// Types race number `n` on the designer's on-screen keys and chooses it.
fn press_number(app: &mut App, n: &str) {
    use ocw_render::workshop::{NumberKey, WorkshopPointer, WorkshopPointerEvent as E};
    use ocw_render::workshop_page::{BlockView, Target};
    run(app, "workshop.dress torso jersey-designer");
    frames(app, 60);
    let view = app.world().resource::<ocw_render::workshop::WorkshopView>();
    let page = view.page.as_ref().expect("the jersey's page");
    let group = page.blocks.iter().find_map(|b| match b {
        BlockView::Value { group, title, .. } if title == "Race number" => Some(*group),
        _ => None,
    });
    let mut events = vec![E::Page(Target::Value(group.expect("the race number")))];
    let key = |k| E::Page(Target::Key(k));
    events.extend(
        n.bytes()
            .map(|b| key(NumberKey::Digit(b.wrapping_sub(b'0')))),
    );
    events.push(key(NumberKey::Ok));
    for e in events {
        app.world_mut().resource_mut::<WorkshopPointer>().0.push(e);
        frames(app, 3);
    }
}

fn race_number(app: &App) -> u16 {
    ocw_ui::profiles::local_rider(app.world())
        .look()
        .design
        .number
}

/// Bug 2026-12-24 "start numbers cannot be changed", in the workshop app:
/// tapped on the on-screen keys, kept in the page's storage over a reload.
#[test]
fn a_race_number_pressed_on_the_keys_is_kept_over_a_reload() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    press_number(&mut app, "427");
    assert_eq!(race_number(&app), 427);
    let mut again = app_on(&storage, Open::Workshop);
    frames(&mut again, 10);
    assert_eq!(race_number(&again), 427);
}

/// A rider made and taken while the workshop is open (it always is, in
/// this app) can be dressed: without a garage the scene took no input at
/// all any more, for good.
#[test]
fn a_rider_made_with_the_workshop_open_gets_a_race_number() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    run(&mut app, "riders.add \"Emil Rouleur\"");
    run(&mut app, "riders.select \"Emil Rouleur\"");
    frames(&mut app, 3);
    press_number(&mut app, "58");
    assert_eq!(race_number(&app), 58);
    let mut again = app_on(&storage, Open::Workshop);
    frames(&mut again, 10);
    assert_eq!(race_number(&again), 58);
}

/// Signed in while the account's workshop is still on its way: no local
/// starter garage is made for the rider (the "garage at once" is for a rider
/// without an account), and the steps taken meanwhile wait for the account's.
#[test]
fn a_rider_waits_for_the_accounts_workshop_while_it_connects() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    run(&mut app, "riders.add \"Emil Rouleur\"");
    run(&mut app, "riders.select \"Emil Rouleur\"");
    frames(&mut app, 10);
    let ws = app.world().resource::<WorkshopState>();
    assert!(ws.connecting && !ws.wallet.is_account());
    let name = ocw_ui::profiles::local_rider(app.world()).name;
    assert_eq!(name, "Emil Rouleur");
    assert!(ws.wallet.get(&name).is_none(), "a local garage was made");
    resync(&mut app);
    frames(&mut app, 5);
    let ws = app.world().resource::<WorkshopState>();
    assert!(ws.wallet.is_account() && ws.wallet.get(&name).is_some());
}

/// Signed in, the race number goes up with the account's rider and is not
/// taken back by its answer.
#[test]
fn signed_in_a_race_number_reaches_the_account_and_stays() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    resync(&mut app);
    let ws = app.world().resource::<WebWorkshop>().clone();
    ws.lock().rider_arrived(None);
    let mut revision = 0;
    // The backend: keeps what is put and answers with it.
    let mut kept = |app: &mut App| {
        for _ in 0..300 {
            app.update();
            let ws = app.world().resource::<WebWorkshop>().clone();
            let mut i = ws.lock();
            if let Some(mut d) = i.rider_put.take() {
                revision += 1;
                d.revision = revision;
                i.rider_came(Some(d.clone()), ocw_ui::profiles::Arrival::Saved);
                return d;
            }
        }
        panic!("the rider was not sent");
    };
    kept(&mut app);
    resync(&mut app);
    frames(&mut app, 5);
    press_number(&mut app, "42");
    assert_eq!(race_number(&app), 42);
    let sent = kept(&mut app);
    assert_eq!(sent.rider["race_number"], 42, "{}", sent.rider);
    frames(&mut app, 200);
    assert_eq!(race_number(&app), 42);
}

const ACCOUNT_PAGE: &str = "https://accounts.example.org/id/account";

fn options_for(query: &str) -> PageOptions {
    parse_query(query).0
}

/// `return=` as the full app takes it (spec 9.2.1 P6): the page's own
/// origin or the accounts server's, nothing else; percent-encoded values
/// are decoded.
#[test]
fn return_is_accepted_only_for_our_origins() {
    let page = "https://ride.example.org";
    let ok = resolve_return(
        &options_for(&format!("open=mirror&return={ACCOUNT_PAGE}")),
        page,
        Some(ISSUER),
    );
    assert_eq!(ok.back.as_deref(), Some(ACCOUNT_PAGE));
    assert_eq!(ok.refused, None);
    let enc = resolve_return(
        &options_for("open=mirror&return=https%3A%2F%2Faccounts.example.org%2Fid%2Faccount"),
        page,
        Some(ISSUER),
    );
    assert_eq!(enc.back.as_deref(), Some(ACCOUNT_PAGE));
    let same = resolve_return(
        &options_for("return=https://ride.example.org/ride/"),
        page,
        Some(ISSUER),
    );
    assert!(same.back.is_some());
    for bad in [
        "https://evil.example/id/account",
        "http://accounts.example.org/id/account",
        "javascript:alert(1)",
    ] {
        let r = resolve_return(&options_for(&format!("return={bad}")), page, Some(ISSUER));
        assert_eq!(r.back, None, "{bad}");
        assert!(r.refused.as_deref().is_some_and(|e| e.contains("refused")));
    }
    assert_eq!(
        resolve_return(&options_for("open=mirror"), page, Some(ISSUER)),
        ReturnTo::default()
    );
}

fn accepted(url: &str) -> ReturnTo {
    ReturnTo {
        back: Some(url.into()),
        ..ReturnTo::default()
    }
}

/// Back out of the dressing room: with `return=` the page goes there (the
/// navigation request), never opens the menu; without it the menu opens.
#[test]
fn back_goes_to_the_return_address_or_the_menu() {
    use ocw_ui::workshop::PageNavigation;
    use ocw_ui::workshop::input::Act;
    for back in [true, false] {
        let storage = PageStorage::memory();
        let mut app = app_back(
            &storage,
            Open::Mirror,
            if back {
                accepted(ACCOUNT_PAGE)
            } else {
                ReturnTo::default()
            },
        );
        frames(&mut app, 200);
        assert_eq!(state_of(&app)["open"], true);
        assert_eq!(app.world().resource::<PageNavigation>().0, None);
        // Back until the scene closes.
        for _ in 0..6 {
            if state_of(&app)["open"] == false {
                break;
            }
            app.world_mut()
                .resource_mut::<WorkshopState>()
                .queued
                .push(Act::Back);
            frames(&mut app, 5);
        }
        frames(&mut app, EMPTY_FRAMES as usize + 10);
        let s = state_of(&app);
        assert_eq!(s["open"], false, "{s}");
        if back {
            assert_eq!(
                app.world().resource::<PageNavigation>().0.as_deref(),
                Some(ACCOUNT_PAGE)
            );
            assert_eq!(s["return"]["back"], ACCOUNT_PAGE);
        } else {
            assert_eq!(app.world().resource::<PageNavigation>().0, None);
            assert_eq!(s["menu"]["open"], true, "{s}");
        }
    }
}

/// The workshop asked for just when the menu is about to come: the scene
/// opens and no menu lies over it, whichever frame it is (2026-12-29).
#[test]
fn the_menu_never_comes_over_the_workshop_just_opened() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 10);
    let mut waited = 0;
    for wait in EMPTY_FRAMES - 8..EMPTY_FRAMES + 2 {
        run(&mut app, "workshop close");
        run(&mut app, "menu close");
        frames(&mut app, wait as usize);
        // (The menu was opened already, before the workshop was asked for.)
        let log = app.world().resource::<ConsoleState>().log();
        if log.last().is_some_and(|l| l.contains("menu open")) {
            break;
        }
        waited = wait;
        app.world_mut()
            .resource_mut::<ocw_render::console::ConsoleState>()
            .queue("workshop open");
        frames(&mut app, 5);
        let s = state_of(&app);
        assert_eq!(s["open"], true, "{wait}: {s}");
        assert_eq!(s["menu"]["open"], false, "{wait}: {s}");
        frames(&mut app, EMPTY_FRAMES as usize + 5);
        assert_eq!(state_of(&app)["menu"]["open"], false, "{wait}");
    }
    // The menu did come at the end, so its very frame was among them.
    assert!(
        (EMPTY_FRAMES - 8..EMPTY_FRAMES).contains(&waited),
        "{waited}"
    );
}

/// "Go Ride!" stays the ride app even with `return=`.
#[test]
fn go_ride_stays_the_ride_app_with_a_return_address() {
    use ocw_ui::workshop::PageNavigation;
    use ocw_ui::workshop::input::Act;
    use ocw_ui::workshop::model::go_ride_point;
    let storage = PageStorage::memory();
    let mut app = app_back(&storage, Open::Workshop, accepted(ACCOUNT_PAGE));
    frames(&mut app, 200);
    run(&mut app, "workshop room");
    frames(&mut app, 100);
    let size = bevy::math::Vec2::new(1280.0, 720.0);
    let at = {
        let ws = app.world().resource::<WorkshopState>();
        let scene = ws.scene.as_ref().expect("open");
        let layout = ocw_assets::workshop::layout(scene.bikes.len());
        go_ride_point(&scene.pose(&layout), &layout, size)
    };
    app.world_mut()
        .resource_mut::<WorkshopState>()
        .queued
        .push(Act::Activate(at));
    frames(&mut app, 3);
    assert_eq!(
        app.world().resource::<PageNavigation>().0.as_deref(),
        Some("../")
    );
}

#[test]
fn the_gpu_memory_json_has_the_sums_and_the_peak() {
    let a = bevy::render::render_resource::GpuAllocated {
        texture_bytes: 3 << 20,
        textures: 4,
        buffer_bytes: 1 << 20,
        buffers: 9,
        peak_bytes: 7 << 20,
    };
    let v: serde_json::Value = serde_json::from_str(&crate::gpu_allocated_json(&a)).unwrap();
    assert_eq!(v["total"], 4 << 20);
    assert_eq!(v["peak"], 7 << 20);
    assert_eq!(v["textures"], 4);
    assert_eq!(v["buffers"], 9);
}

/// The iPhone of the memory measurement (4Q *The phone's memory*): a
/// Firefox-iOS user agent, touch, as the page's `window.ocwDeviceInfo`.
fn iphone() -> DeviceInfo {
    DeviceInfo::from_json(
        r#"{"mobile": true, "coarse_pointer": true, "max_touch_points": 5,
            "user_agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) FxiOS/145.0 Mobile/15E148 Safari/605.1.15",
            "platform": "iPhone", "pixel_ratio": 3}"#,
    )
}

/// The app headless with the page's GPU API and device (the quality is
/// resolved at its first frame).
fn app_with(storage: &PageStorage, open: Open, api: GpuApi, device: DeviceInfo) -> App {
    let mut app = app_on(storage, open);
    app.insert_resource(QualityContext {
        api,
        device,
        xr: None,
        xr_level: None,
        xr_offered: None,
    });
    app
}

#[test]
fn webgpu_uses_the_same_phone_picture_limit_in_the_shared_workshop() {
    use ocw_render::thumbs::Thumbnails;

    // Install the shared workshop through its plugins without the standalone
    // page's renderer setup. The ride can open the same pages directly.
    for (device, limit) in [
        (iphone(), 48),
        (DeviceInfo::from_json(r#"{"mobile":true}"#), 48),
        (DeviceInfo::default(), 160),
    ] {
        let mut app = app_with(
            &PageStorage::memory(),
            Open::Workshop,
            GpuApi::WebGpu,
            device,
        );
        app.init_resource::<Thumbnails>();
        frames(&mut app, 2);
        assert_eq!(state_of(&app)["pictures"]["limit"], limit);
    }
}

#[test]
fn a_phone_takes_the_small_shadow_maps_and_desktops_keep_theirs() {
    let p = phone_memory(&iphone());
    assert!(p.phone);
    assert_eq!(p.shadow_map_cap, Some(1024));
    assert_eq!(p.point_shadow_px, Some(16));
    let android = DeviceInfo::from_json(r#"{"mobile": true}"#);
    assert!(phone_memory(&android).phone);
    let desktop = phone_memory(&DeviceInfo::default());
    assert_eq!(
        desktop,
        PhoneMemory {
            phone: false,
            shadow_map_cap: None,
            point_shadow_px: None
        }
    );
    // A big touch screen that is no phone: as the desktop.
    let laptop = DeviceInfo::from_json(r#"{"max_touch_points": 10, "cores": 16}"#);
    assert!(!phone_memory(&laptop).phone);
}

#[test]
fn the_menu_camera_is_off_under_the_scene_and_takes_its_msaa() {
    use bevy::render::view::Msaa;
    assert_eq!(menu_camera_plan(true, Msaa::Off, true), (false, Msaa::Off));
    assert_eq!(
        menu_camera_plan(false, Msaa::Sample4, true),
        (true, Msaa::Off)
    );
    assert_eq!(
        menu_camera_plan(false, Msaa::Sample4, false),
        (true, Msaa::Sample4),
        "the desktop's WebGPU as before"
    );
}

/// The quality the app resolves at the start (4Q, the phone's memory):
/// Low without MSAA on the iPhone's WebGL 2 and on a phone's WebGPU, High
/// with 4× MSAA on the desktop's WebGPU – the look as before.
#[test]
fn phones_and_webgl2_draw_at_low_and_desktops_at_high() {
    use bevy::render::view::Msaa;
    use ocw_render::quality::QualityLevel;
    let level = |api, device| {
        let mut app = app_with(&PageStorage::memory(), Open::Mirror, api, device);
        frames(&mut app, 3);
        app.world().resource::<RenderQuality>().0
    };
    let q = level(GpuApi::WebGl2, iphone());
    assert_eq!((q.level, q.msaa()), (QualityLevel::Low, Msaa::Off));
    let q = level(GpuApi::WebGpu, iphone());
    assert_eq!((q.level, q.msaa()), (QualityLevel::Low, Msaa::Off));
    let q = level(GpuApi::WebGl2, DeviceInfo::default());
    assert_eq!(q.level, QualityLevel::Low, "WebGL 2 on a desktop: no MSAA");
    let q = level(GpuApi::WebGpu, DeviceInfo::default());
    assert_eq!((q.level, q.msaa()), (QualityLevel::High, Msaa::Sample4));
    // `quality` works in the workshop app too.
    let mut app = app_with(
        &PageStorage::memory(),
        Open::Workshop,
        GpuApi::WebGpu,
        DeviceInfo::default(),
    );
    frames(&mut app, 3);
    let out = run(&mut app, "quality low");
    assert!(out.contains("quality: low"), "{out}");
}

fn decor_small_of(app: &App) -> Option<bool> {
    app.world()
        .get_resource::<ocw_ui::workshop::decor::WorkshopDecor>()
        .and_then(|d| d.view.as_ref().map(|v| v.0.small))
}

/// The decoration's atlases follow the quality and the window (4Q, the
/// phone's memory): an iPhone's room the small ones from the start; a
/// desktop's the full-size ones – until its window is narrowed to a
/// phone's, then the small ones (the size decided after the window's real
/// size, not at Bevy's first 1280 × 720).
#[test]
fn the_decoration_is_small_on_phones_and_follows_the_window() {
    let mut app = app_with(
        &PageStorage::memory(),
        Open::Mirror,
        GpuApi::WebGl2,
        iphone(),
    );
    frames(&mut app, 20);
    assert_eq!(decor_small_of(&app), Some(true));

    let mut app = app_with(
        &PageStorage::memory(),
        Open::Workshop,
        GpuApi::WebGpu,
        DeviceInfo::default(),
    );
    let mut window = Window::default();
    window.resolution.set(1280.0, 800.0);
    let w = app.world_mut().spawn(window).id();
    frames(&mut app, 20);
    assert_eq!(decor_small_of(&app), Some(false), "the desktop's look");
    app.world_mut()
        .get_mut::<Window>(w)
        .unwrap()
        .resolution
        .set(430.0, 932.0);
    frames(&mut app, 3);
    assert_eq!(decor_small_of(&app), Some(true), "a phone-sized window");
    assert!(ocw_ui::workshop::decor_small(
        false,
        Some(Vec2::new(599.0, 900.0))
    ));
    assert!(!ocw_ui::workshop::decor_small(
        false,
        Some(Vec2::new(1280.0, 720.0))
    ));
    assert!(!ocw_ui::workshop::decor_small(false, None));
    assert!(ocw_ui::workshop::decor_small(true, None));
}

/// Regression (the user's iPhone, 2026-12-19: dark blocks with straight,
/// jumping edges flickered over the floor below and right of the stand):
/// on iOS WebKit with the WebGL 2 build the page draws no shadow maps, as
/// the browser app (10G) – `noshadow=0` turns them on there, `noshadow=1`
/// off anywhere; Android, desktops and iOS on WebGPU keep them.
#[test]
fn ios_webkit_on_webgl2_draws_the_workshop_without_shadow_maps() {
    use ocw_render::switches::ShadowsOffWhy;
    let android = DeviceInfo {
        mobile: true,
        coarse_pointer: true,
        ..DeviceInfo::default()
    };
    assert!(iphone().ios);
    assert_eq!(
        shadows_off(&iphone(), GpuApi::WebGl2, None),
        Some(ShadowsOffWhy::IosWebKit)
    );
    assert_eq!(shadows_off(&iphone(), GpuApi::WebGl2, Some(false)), None);
    assert_eq!(shadows_off(&iphone(), GpuApi::WebGpu, None), None);
    assert_eq!(shadows_off(&android, GpuApi::WebGl2, None), None);
    assert_eq!(
        shadows_off(&DeviceInfo::default(), GpuApi::WebGpu, None),
        None
    );
    assert_eq!(
        shadows_off(&DeviceInfo::default(), GpuApi::WebGpu, Some(true)),
        Some(ShadowsOffWhy::Switch)
    );
    // The page's query.
    assert_eq!(parse_query("noshadow=0").0.noshadow, Some(false));
    assert_eq!(
        parse_query("?open=mirror&noshadow=1").0.noshadow,
        Some(true)
    );
    assert_eq!(parse_query("").0.noshadow, None);
    assert_eq!(parse_query("noshadow=yes").1.len(), 1);
}

/// … and through the app's glue: the room's stand spot, spawned with its
/// shadow when the scene opens, draws without it from its first frame on
/// an iPhone's page (WebGL 2), and keeps it elsewhere.
#[test]
fn the_stand_spot_casts_no_shadow_on_an_iphones_webgl2_page() {
    for (api, casts) in [(GpuApi::WebGl2, false), (GpuApi::WebGpu, true)] {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        add_render_switches(&mut app, shadows_off(&iphone(), api, None));
        app.update();
        // As `ocw_render::workshop` spawns it when the scene opens.
        let spot = app
            .world_mut()
            .spawn(bevy::light::SpotLight {
                shadow_maps_enabled: true,
                ..default()
            })
            .id();
        app.update();
        let s = app.world().get::<bevy::light::SpotLight>(spot).unwrap();
        assert_eq!(s.shadow_maps_enabled, casts, "{api:?}");
        app.update();
        let s = app.world().get::<bevy::light::SpotLight>(spot).unwrap();
        assert_eq!(s.shadow_maps_enabled, casts, "{api:?}: stays");
    }
}

/// The corner shows the build id (the user's request, 2026-12-21): the
/// browser app's text for the same build (version, commit, "web", GPU API).
#[test]
fn the_version_line_is_the_ride_apps_text() {
    let mut app = app_on(&PageStorage::memory(), Open::Workshop);
    frames(&mut app, 2);
    let id = build_id();
    assert!(id.starts_with(env!("CARGO_PKG_VERSION")), "{id}");
    assert!(id.contains(" web "), "{id}");
    let shown: Vec<String> = app
        .world_mut()
        .query_filtered::<&Text, With<VersionText>>()
        .iter(app.world())
        .map(|t| t.0.clone())
        .collect();
    assert_eq!(shown, vec![id]);
}

/// The simple workshop's order (4T stage 1): every look its pages offer –
/// colours, designs, numbers, shine, cut, hair, face, glasses, lens – is on
/// after the console line its press runs, also over a bought pair of
/// glasses and the self-tinting lens.
#[test]
fn every_look_of_the_simple_workshop_is_put_on_by_its_line() {
    use ocw_ui::workshop::order::{self, GroupId, Here, Press, Status, Tab, What};
    use ocw_ui::workshop::picker::CharSlot;

    fn with<T>(app: &App, f: impl FnOnce(&Here) -> T) -> T {
        let rider = ocw_ui::profiles::local_rider(app.world());
        let g = app.world().resource::<WorkshopState>();
        let garage = g.wallet.get(&rider.name).expect("a garage");
        let mut look = rider.look();
        look.character = rider.character();
        f(&Here {
            cat: ocw_assets::shipped::catalogue(),
            garage,
            bike: garage.active_bike(),
            look,
            weight_kg: rider.weight_kg,
            balance: 0,
            access: order::Access::Open,
            undo: false,
            hang_frames: true,
            swap_frames: true,
            waiting: false,
            tried: None,
            full_build: false,
            answers: order::Answers::default(),
        })
    }

    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    run(&mut app, "hearts.grant 5000");
    let wear = |app: &mut App, id: &str| {
        run(app, &format!("workshop.buy {id}"));
        let worn = with(app, |h| h.garage.items.iter().any(|i| i.part == id));
        assert!(worn, "{id} was not bought");
    };
    wear(&mut app, "glasses.retro.mid");
    let groups: Vec<GroupId> = with(&app, |h| {
        Tab::ALL
            .into_iter()
            .flat_map(|t| t.rows(h.answers))
            .flat_map(|r| order::page(h, *r).groups)
            .map(|g| g.id)
            .collect()
    });
    let mut tried = 0;
    for id in groups {
        let all = with(&app, |h| order::choices(h, id));
        // The one that is on goes last: then it is not on any more.
        let (on, off): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| c.status == Status::OnNow);
        for c in off.into_iter().chain(on) {
            let look = with(&app, |h| order::look_with(h.look, &c.what).is_some());
            if !look || matches!(c.what, What::Number(n) if n % 111 > 1) {
                continue;
            }
            // Bought things that a free choice takes the place of.
            if matches!(id, GroupId::Colour(ocw_ui::workshop::designer::Field::Lens)) {
                run(&mut app, "workshop.buy lens.self-tinting.mid");
            }
            // (The free glasses took the pair off; only a pair has a frame.)
            if matches!(id, GroupId::Char(CharSlot::GlassesFrame)) {
                run(&mut app, "workshop.buy glasses.retro.mid");
            }
            let line = with(&app, |h| {
                let now = order::choices(h, id);
                let Some(c) = now.iter().find(|x| x.what == c.what) else {
                    // A colour outside the palette is there while it is on.
                    assert_eq!(c.status, Status::OnNow, "{c:?} is gone");
                    return None;
                };
                match order::press(h, c) {
                    Press::PutOn(l) => Some(l),
                    Press::Nothing => None,
                    p => panic!("{c:?}: {p:?}"),
                }
            });
            let Some(line) = line else { continue };
            let said = run(&mut app, &line);
            let status = with(&app, |h| {
                let now = order::choices(h, id);
                now.into_iter().find(|x| x.what == c.what).map(|x| x.status)
            });
            assert_eq!(status, Some(Status::OnNow), "{id:?}: {line}: {said}");
            tried += 1;
        }
    }
    assert!(tried > 200, "{tried}");
}

/// *Rider* → *Name, height, weight* on the page: the rider's own page and
/// back to the tab; the new name and its garage are in the storage. Signed
/// in, the change goes to the account.
#[test]
fn the_riders_own_page_changes_the_page_s_or_the_accounts_rider() {
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 60);
    let press = |app: &mut App, t| {
        app.world_mut()
            .resource_mut::<ocw_render::workshop::WorkshopPointer>()
            .0
            .push(ocw_render::workshop::WorkshopPointerEvent::Page(t));
        frames(app, 30);
    };
    use ocw_render::workshop_page::Target;
    press(&mut app, Target::Tab(2));
    let own = app
        .world()
        .resource::<ocw_render::workshop::WorkshopView>()
        .page
        .as_ref()
        .unwrap()
        .list
        .iter()
        .position(|r| r.name == "Name, height, weight")
        .expect("the row");
    press(&mut app, Target::Row(own));
    let s = state_of(&app);
    let first = s["menu"]["items"][0].as_str().unwrap_or_default();
    assert!(first.starts_with("Name:"), "the rider's own page: {s}");
    let out = run(&mut app, "riders.own --rename \"Bea Climber\" --height 168");
    assert!(out.contains("Bea Climber"), "{out}");
    run(&mut app, "menu back");
    frames(&mut app, 30);
    let s = state_of(&app);
    assert_eq!(s["menu"]["open"], false, "{s}");
    assert_eq!(s["page"]["tab"], "Rider", "{s}");
    assert_eq!(s["wallet"]["balance"], 1000, "{s}");
    let mut again = app_on(&storage, Open::Workshop);
    frames(&mut again, 10);
    let t = state_of(&again);
    assert_eq!(t["rider"]["name"], "Bea Climber");
    assert_eq!(t["riders"], serde_json::json!(["Bea Climber"]));

    // The account's rider: up to the account, the page's stays as it was.
    let ada = ocw_client::riders::Rider {
        name: "Ada Rider".into(),
        ..Default::default()
    };
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    resync(&mut app);
    app.world()
        .resource::<WebWorkshop>()
        .lock()
        .rider_arrived(Some(ocw_account_api::rider::RiderDoc {
            name: ada.name.clone(),
            rider: serde_json::to_value(&ada).unwrap(),
            revision: 1,
            updated_at: 5,
        }));
    frames(&mut app, 10);
    assert_eq!(state_of(&app)["rider"]["name"], "Ada Rider");
    run(&mut app, "riders.own --weight 61");
    let mut put = None;
    for _ in 0..300 {
        app.update();
        put = (app.world().resource::<WebWorkshop>().lock().rider_put).take();
        if put.is_some() {
            break;
        }
    }
    let put = put.expect("the change goes to the account");
    let rider: ocw_client::riders::Rider = serde_json::from_value(put.rider).unwrap();
    assert_eq!((rider.name.as_str(), rider.weight_kg), ("Ada Rider", 61.0));
    let p = app.world().resource::<ocw_ui::profiles::RiderProfiles>();
    assert_eq!(p.riders.riders.len(), 1);
    assert_eq!(p.riders.riders[0].name, "Bea Climber");
}
