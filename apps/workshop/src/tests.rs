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
    app.world().resource::<ConsoleState>().log()[before..].join("\n")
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
    assert_eq!(s["view"], "Overview", "{s}");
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
    let view = s["view"].as_str().unwrap_or_default().to_owned();
    assert!(
        view.starts_with("Mirror") || view.starts_with("Dress"),
        "the dressing room: {s}"
    );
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

/// A key pressed and let go, as the window sends it.
fn tap(app: &mut App, key: KeyCode) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.clear();
    keys.release(key);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .clear();
    app.update();
}

/// Regression (signed in, pressing on paid twice): while the account has not
/// answered a purchase, the same keys again – the tile, *Buy* – send no second
/// one, and no question is left open that the next press after the answer
/// would pay for.
#[test]
fn signed_in_pressing_on_never_pays_twice() {
    use ocw_render::workshop::{
        PickerView, WorkshopPointer, WorkshopPointerEvent as E, WorkshopView,
    };
    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Mirror);
    frames(&mut app, 60);
    sign_in(&mut app, "acc-ada", "Ada Rider");
    frames(&mut app, 3);
    resync(&mut app);
    frames(&mut app, 5);
    let ws = app.world().resource::<WebWorkshop>().clone();
    run(&mut app, "workshop.dress face glasses");
    frames(&mut app, 60);
    resync(&mut app);
    frames(&mut app, 3);
    let picker = |app: &App| -> PickerView {
        let view = app.world().resource::<WorkshopView>();
        view.picker.clone().expect("the glasses' tiles")
    };
    let buys = |app: &App| {
        picker(app)
            .dialog
            .is_some_and(|d| d.title.starts_with("Buy "))
    };
    let bought = || {
        let sent = ws.lock().sent.clone();
        sent.iter()
            .filter(|a| matches!(a, Action::BuyPart { .. }))
            .count()
    };
    // The first tile that costs something, with the arrows.
    let ask = |app: &mut App| {
        for _ in 0..picker(app).rows.len() {
            tap(app, KeyCode::Enter);
            if buys(app) {
                return true;
            }
            tap(app, KeyCode::ArrowRight);
        }
        false
    };
    assert!(ask(&mut app), "no tile to buy");
    // *Buy* and at once the tile again, before the wait shows.
    let tile = picker(&app).focus;
    app.world_mut()
        .resource_mut::<WorkshopPointer>()
        .0
        .extend([E::Button(0), E::RowClick(tile)]);
    frames(&mut app, 3);
    assert_eq!(bought(), 1);
    assert!(
        !buys(&app),
        "the question is open while the account answers"
    );
    // Pressing on: the tile and *Buy*, with the mouse and the keys.
    for e in [E::RowClick(tile), E::Button(0), E::RowClick(tile)] {
        app.world_mut().resource_mut::<WorkshopPointer>().0.push(e);
        frames(&mut app, 3);
    }
    tap(&mut app, KeyCode::Enter);
    assert_eq!(bought(), 1, "paid twice before the answer");
    // The account answers: bought, once.
    let answer = ocw_account_api::workshop::ActionAnswer {
        message: "Bought the glasses".into(),
        hearts: 3560,
        garage: AccountGarage::starter("Ada Rider"),
        item: None,
        bike: None,
        paid: 40,
        refund: 0,
        fitted: vec![],
    };
    let key = ws.lock().keys.last().unwrap().clone();
    ws.lock().acted("acc-ada", &key, Ok(answer), 6);
    frames(&mut app, 3);
    assert!(!buys(&app), "a question from before the answer is open");
    // Answered: the shop is open again.
    assert!(ask(&mut app), "nothing to buy after the answer");
}

/// Clicks through the wheels' tiles to the first button starting with
/// `button` (to buy: the entry-level wheels') and presses it; `false`:
/// there is none.
fn press(app: &mut App, button: &str) -> bool {
    use ocw_render::workshop::{WorkshopPointer, WorkshopPointerEvent, WorkshopView};
    let picker = |app: &App| app.world().resource::<WorkshopView>().picker.clone();
    if picker(app).is_none() {
        tap(app, KeyCode::Enter);
        frames(app, 45);
    }
    let click = |app: &mut App, e| {
        app.world_mut().resource_mut::<WorkshopPointer>().0.push(e);
        frames(app, 3);
    };
    let p = picker(app).expect("the wheels' tiles");
    if p.dialog.is_some() {
        tap(app, KeyCode::Escape);
    }
    let cat = ocw_assets::shipped::catalogue();
    let entry = &cat.get("wheels.road-alloy.entry").unwrap().name;
    for row in 0..p.rows.len() {
        click(app, WorkshopPointerEvent::RowClick(row));
        let Some(d) = picker(app).and_then(|p| p.dialog) else {
            continue;
        };
        if let Some(i) = d.buttons.iter().position(|b| b.starts_with(button))
            && (button != "Buy" || d.title.contains(entry.as_str()))
        {
            click(app, WorkshopPointerEvent::Button(i));
            return true;
        }
        tap(app, KeyCode::Escape);
    }
    false
}

/// Signed in at the road bike's wheels: an entry-level pair on the wall
/// besides the bike's own, the front wheel damaged. The account's state.
fn at_the_wheels() -> (App, WebWorkshop, AccountWorkshop) {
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
    ws.lock().synced_ok(state.clone(), 5);
    frames(&mut app, 3);
    run(&mut app, "workshop station 3");
    frames(&mut app, 60);
    let slots = ocw_assets::bikes::HOTSPOT_SLOTS;
    let wheels = slots.iter().position(|s| *s == "wheels").unwrap();
    let hotspot = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        s.scene.as_ref().expect("open").hotspot
    };
    for _ in slots {
        if hotspot(&app) == wheels {
            break;
        }
        tap(&mut app, KeyCode::KeyE);
    }
    assert_eq!(hotspot(&app), wheels);
    (app, ws, state)
}

/// Regression (signed in, paid twice): no answer to a purchase, a sale or a
/// repair. The page asks again with the same key; it gives up, the garage
/// fetched then does not show it, and the same button is the same request.
/// Answered or refused, the button is another one.
#[test]
fn signed_in_a_lost_answer_never_pays_twice() {
    for button in ["Buy", "Sell", "Repair"] {
        let (mut app, ws, before) = at_the_wheels();
        assert!(press(&mut app, button), "nothing to press: {button}");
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
        assert!(press(&mut app, button));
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
        assert!(press(&mut app, button));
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
        assert!(press(&mut app, button));
        let keys = ws.lock().keys.clone();
        assert_eq!(keys.len(), 6, "{button}");
        assert!(
            keys[4] != keys[0] && keys[5] != keys[4] && keys[5] != keys[0],
            "{button}: {keys:?}"
        );
    }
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

/// Go Ride! hangs on the workshop room's exit door in the 3D scene (where
/// the door is in the picture, else at the left edge; never in the top left corner, where the account page's back button is), and a
/// tap on it asks the page to open the ride app in this tab – the app has
/// no ride of its own (4Q; the user, 2026-12-07).
#[test]
fn go_ride_is_on_the_door_and_opens_the_ride_app() {
    use ocw_ui::workshop::PageNavigation;
    use ocw_ui::workshop::input::Act;
    use ocw_ui::workshop::model::go_ride_point;

    let storage = PageStorage::memory();
    let mut app = app_on(&storage, Open::Workshop);
    frames(&mut app, 200);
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
    let view = app.world().resource::<ocw_render::workshop::WorkshopView>();
    let s = view
        .picker
        .as_ref()
        .and_then(|p| p.swatches.as_ref())
        .expect("a swatch row");
    assert!(s.label.contains("#1565C0"), "{}", s.label);
    assert_eq!(s.colours[s.selected], ocw_core::Rgb(0x1565C0));
}

/// Types race number `n` on the designer's on-screen keys and chooses it.
fn press_number(app: &mut App, n: &str) {
    use ocw_render::workshop::{NumberKey, WorkshopPointer, WorkshopPointerEvent as E};
    run(app, "workshop.dress torso jersey-designer");
    frames(app, 60);
    let rows = app
        .world()
        .resource::<ocw_render::workshop::WorkshopView>()
        .picker
        .as_ref()
        .expect("the designer")
        .rows
        .clone();
    let row = rows.iter().position(|r| r.left == "Race number").unwrap();
    let mut events = vec![E::RowClick(row)];
    events.extend(
        n.bytes()
            .map(|b| E::Key(NumberKey::Digit(b.wrapping_sub(b'0')))),
    );
    events.push(E::Key(NumberKey::Ok));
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
        for _ in 0..4 {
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

/// "Go Ride!" stays the ride app even with `return=`.
#[test]
fn go_ride_stays_the_ride_app_with_a_return_address() {
    use ocw_ui::workshop::PageNavigation;
    use ocw_ui::workshop::input::Act;
    use ocw_ui::workshop::model::go_ride_point;
    let storage = PageStorage::memory();
    let mut app = app_back(&storage, Open::Workshop, accepted(ACCOUNT_PAGE));
    frames(&mut app, 200);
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
