//! The workshop (spec §14 Phase 4, 4A–4F; milestones W1 *Scene* and W2
//! *Parts*): choosing *Workshop* in the menu opens a 3D bicycle workshop
//! over the running ride (autodrive meanwhile, the ride window shows it).
//! The selected bike stands on a repair stand, the rider's other bikes
//! hang on the wall; parts are chosen at their hotspots on the stand bike
//! and bought with hearts (♥) earned by riding.
//!
//! [`model`] is the Bevy-free scene (zones, bikes, swap, hotspots, picker),
//! [`camera`] its camera states, [`nav`] screen-space navigation, [`input`]
//! the four devices, [`picker`] the part picker, [`wallet`] the local
//! wallet and garage. This module is the Bevy glue: devices → actions →
//! model → [`WorkshopView`] (drawn by `ocw_render::workshop`); every
//! change is a console command line (`workshop.buy`, `bikes.select` …),
//! and leaving the workshop applies the bike (`BikeChange`, 4L Q1).
//!
//! Both apps (spec 14 Phase 4, 4O part 3; B6): the module moved from the
//! desktop into `ocw-ui`; each app inserts its [`WorkshopHost`] (how the
//! ride runs, the wallet's folder, the account) and reaches its client and
//! server through [`crate::RideAccess`] ([`RideNow`]). Signed in, the
//! workshop is the account's (the desktop's `ocw-account` thread, the
//! browser's `fetch()` calls); signed out, the desktop's local test wallet,
//! while the browser's anonymous rider stays locked (Phase 10 Q5).
//!
//! W4 (spec 4C): the mirror is the character editor – the free character
//! (`character` command: build, skin, face, hair, glasses; the height
//! comes from the rider profile) and the kit (bought and worn like parts,
//! `workshop.buy helmet.tt.top`), *Try on the bike*; the look and the kit
//! ids go to the server with the bike when the workshop closes.
//!
//! Phase 8 T6: the jersey designer ([`designer`]; `kit.design` command:
//! pattern, three colours, race number, the pattern on the helmet, the
//! colours of shorts, socks, shoes and gloves, helmet and shoe finish –
//! free, saved in the rider profile, sent with the look).

pub mod bench;
pub mod camera;
#[cfg(test)]
mod coverage_tests;
pub mod decor;
pub mod designer;
pub mod host;
pub mod input;
pub mod model;
pub mod nav;
pub mod order;
#[cfg(test)]
mod order_tests;
pub mod pages;
pub mod picker;
pub mod wallet;

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::{Arg, ArgAction, Command};
use ocw_assets::parts::{Catalogue, Slot};
use ocw_core::{ProfileId, Rgb, RiderLook};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::menu::InputContext;
use ocw_render::workshop::{
    BikeModels, BikeView, PartView, RiderShow, WorkshopCorePlugin, WorkshopPointer,
    WorkshopPointerEvent, WorkshopView, bike_corners, bike_pose,
};
use ocw_render::workshop_page::Target;
use wallet::shown as hearts;

use crate::profiles::RiderProfiles;
pub use host::{ActAnswer, WorkshopHost, WorkshopUpdate, host};

use input::{Act, ActiveInput, Gestures, MouseState, Pad, StickLatch, Touch};
use model::{Ctx, Out, Workshop};
use ocw_account_api::workshop::Action;
use wallet::{AccountView, Garage, Wallet};

/// A page the app asks the browser to open in the same tab (the workshop
/// app's "Go Ride!": the ride app, spec 4Q); the browser side takes it and
/// calls `location.assign`, tests read it.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct PageNavigation(pub Option<String>);

pub struct WorkshopPlugin;

/// What the box of the open page says after a change (4T), and how a
/// purchase is taken back.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub said: String,
    undo: Option<wallet::Undo>,
    /// It did not happen: this is why.
    refused: bool,
}

impl Offer {
    fn said(said: impl Into<String>) -> Self {
        Self {
            said: said.into(),
            undo: None,
            refused: false,
        }
    }

    fn done(&self) -> Option<(&str, bool)> {
        (!self.refused).then_some((self.said.as_str(), self.undo.is_some()))
    }

    fn refusal(&self) -> Option<&str> {
        self.refused.then_some(self.said.as_str())
    }
}

/// A pointer that left a row is "away" after this long (s).
pub const LEAVE_DELAY_S: f64 = 0.15;

/// After a press on a button that pays or asks the pointer's next one counts
/// only after this long (s): *Undo*, the question's *Yes* or the next repair
/// takes its place, and a double click is one decision.
pub const DOUBLE_PRESS_S: f64 = 0.4;

/// After a press put something else in the panel's place (a page for the
/// list, another tab, the room) the pointer's next one within
/// [`DOUBLE_PRESS_S`] and this near (px) is the same double tap: it does not
/// press what lies there now.
pub const DOUBLE_PRESS_PX: f32 = 40.0;

/// The workshop's state in the app.
#[derive(Resource)]
pub struct WorkshopState {
    pub wallet: Wallet,
    pub scene: Option<Workshop>,
    /// What the last purchase, sale or repair did (4T), until the page is
    /// left.
    offer: Option<Offer>,
    shown_access: Option<order::Access>,
    /// Actions from the console command `workshop`, applied next frame
    /// (public for the apps' tests).
    #[doc(hidden)]
    pub queued: Vec<Act>,
    /// `workshop.page --choose`: pressed one after the other, once each is
    /// on the page.
    wanted: std::collections::VecDeque<String>,
    mouse: MouseState,
    latch: StickLatch,
    gestures: Gestures,
    pub active: ActiveInput,
    last_touch_s: f64,
    /// The pointer left a row at this time (spec 4R): the preview ends
    /// after [`LEAVE_DELAY_S`] unless it is over another row by then (the
    /// gap between two tiles is no leaving).
    leave_at: Option<f64>,
    /// The pointer pressed *Buy*, *Sell*, *Yes* or a repair then
    /// ([`DOUBLE_PRESS_S`]).
    box_at: Option<f64>,
    /// Where the pointer or the finger was last.
    pointer_at: Option<Vec2>,
    /// When and where a press put something else in the panel's place
    /// ([`DOUBLE_PRESS_PX`]).
    replaced: Option<(f64, Vec2)>,
    /// The menu lay over the workshop in the last frame.
    under_menu: bool,
    /// ← / → held on the race number.
    hold: input::HoldRepeat,
    /// Hearts of this session already booked, and the session they belong to.
    credited: u32,
    session: f64,
    last_distance: Option<f64>,
    pub ride_window: bool,
    /// The mirror's reflection (off: the low-quality direct front view,
    /// `workshop.mirror off`).
    pub mirror: bool,
    /// Booked hearts are saved at most this often (s).
    dirty: bool,
    save_in: f64,
    /// The session whose damage is kept, and the bike it started on (the
    /// server's damage is that bike's, also after a swap in the workshop).
    damage_session: f64,
    ride_bike: Option<String>,
    /// The server's damage last kept (per mille: rider, parts, spare):
    /// only a change of it is written, so a repair in the workshop is not
    /// overwritten before the server has it.
    last_damage: Option<Vec<u32>>,
    /// Signed in (spec 14 Phase 4, 4O): the local test wallet set aside
    /// while `wallet` is the account's; back when signed out.
    local: Option<Wallet>,
    /// The account workshop's generation last taken.
    account_gen: u64,
    /// Signed in, the account's workshop not known yet: "connecting".
    pub connecting: bool,
    /// The page has the way back (the browser's `?open=` from the account
    /// page): the list has no ‹ Back ([`model::Workshop::page_back`]).
    pub page_back: bool,
    /// The scene is the start room (spec 3.2.8): it opens at the wall with
    /// the list, and Back from the workshop leads to the list.
    pub room: bool,
    /// The tab open last: the workshop opens there again.
    pub last_tab: order::Tab,
    /// The start room's list is wanted ([`crate::room`] opens it once the
    /// camera is there).
    pub to_list: bool,
    /// The flight at the app's start waits (the room is not drawn steadily
    /// yet: its cover lies over it).
    pub hold_flight: bool,
    /// Account actions sent and not answered: id → apply the bike after.
    pending: std::collections::BTreeMap<u64, bool>,
    /// Those of them that pay or give back hearts: until they are answered
    /// the pages offer no other one, and the same one is never sent twice.
    paying: std::collections::BTreeMap<u64, Action>,
    /// Those that put a bike on the stand.
    selecting: std::collections::BTreeSet<u64>,
    /// The stand may show another bike than the garage's active one
    /// ([`follow_active`]).
    stand_wrong: bool,
    /// The active bike as last seen (its id).
    active_seen: Option<String>,
    next_action: u64,
    /// The ride's damage for the account, sent when it answers (the
    /// newest replaces an unsent one).
    damage_report: Option<Action>,
    /// Actions sent without a word in the console (the damage reports).
    quiet: std::collections::BTreeSet<u64>,
    /// The account's workshop as last synced (the garage again under a
    /// new rider name, W5b).
    account_state: Option<ocw_account_api::workshop::WorkshopState>,
}

impl WorkshopState {
    fn new(wallet: Wallet) -> Self {
        Self {
            wallet,
            scene: None,
            offer: None,
            shown_access: None,
            queued: Vec::new(),
            wanted: std::collections::VecDeque::new(),
            mouse: MouseState::default(),
            latch: StickLatch::default(),
            gestures: Gestures::default(),
            active: ActiveInput::Keyboard,
            last_touch_s: f64::NEG_INFINITY,
            leave_at: None,
            box_at: None,
            pointer_at: None,
            replaced: None,
            under_menu: false,
            hold: input::HoldRepeat::default(),
            credited: 0,
            session: f64::NAN,
            last_distance: None,
            ride_window: true,
            mirror: true,
            dirty: false,
            save_in: 0.0,
            damage_session: f64::NAN,
            ride_bike: None,
            last_damage: None,
            local: None,
            account_gen: 0,
            connecting: false,
            page_back: false,
            room: false,
            last_tab: order::Tab::Bike,
            to_list: false,
            hold_flight: false,
            pending: std::collections::BTreeMap::new(),
            paying: std::collections::BTreeMap::new(),
            selecting: std::collections::BTreeSet::new(),
            stand_wrong: false,
            active_seen: None,
            next_action: 0,
            damage_report: None,
            quiet: std::collections::BTreeSet::new(),
            account_state: None,
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.dirty = false;
        self.wallet.save()
    }

    /// Account actions sent and not answered yet (a page waits for them
    /// before it leaves, spec 9.2.1 P6).
    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }
}

fn cat() -> &'static Catalogue {
    ocw_assets::shipped::catalogue()
}

/// The riding rider's name (the wallet's key) and bike profile.
fn rider(world: &World) -> (String, ProfileId) {
    let r = crate::profiles::local_rider(world);
    (r.name.clone(), r.bike())
}

/// The part ids on the bike `rider` rides (the garage's active bike, if
/// it is of the riding `profile`) and the worn kit, for the hello (spec
/// §14 Phase 4, 4G, 4C).
pub fn riding_parts(world: &World, rider: &str, profile: ProfileId) -> Vec<String> {
    let Some(g) = world
        .get_resource::<WorkshopState>()
        .and_then(|s| s.wallet.get(rider))
    else {
        return Vec::new();
    };
    if g.active_bike().profile() == profile {
        g.riding_ids(g.active_bike())
    } else {
        g.kit_ids()
    }
}

/// `look` as `rider` rides with it: the frame in the paint of the garage's
/// active bike, where that is the bike ridden (as [`riding_parts`]). Without
/// it a ride out of the start room began on a dark bike while the room
/// showed its livery (spec 3.2.8).
pub fn riding_look(world: &World, rider: &str, profile: ProfileId, look: RiderLook) -> RiderLook {
    let paint = world
        .get_resource::<WorkshopState>()
        .and_then(|s| s.wallet.get(rider))
        .map(|g| g.active_bike())
        .filter(|b| b.profile() == profile)
        .and_then(|b| b.paint());
    RiderLook {
        frame: paint.unwrap_or(look.frame),
        ..look
    }
}

/// The condition the next ride carries over (spec §14 Phase 12 Q6): the
/// rider's injury healed over the real time since, and the parts of the
/// garage's active bike; `None`: fresh.
pub fn riding_damage(world: &World, rider: &str) -> Option<ocw_protocol::v1::DamageState> {
    let s = world.get_resource::<WorkshopState>()?;
    let g = s.wallet.get(rider)?;
    let carried = g.carried(g.active_bike());
    ocw_client::damage::Carried::hello(carried.as_ref(), false, s.wallet.clock())
}

/// How the garage works in this session (spec 3.2.4 Q4).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayMode {
    /// The wallet's rules: hearts, prices, locks (Phase 4, 4E; the tests,
    /// and the base of Campaign mode, postponed: one old rusty city bike at
    /// the start, the rest earned).
    #[default]
    Hearts,
    /// *Ride locally*: every bike and all gear free, no hearts.
    Training,
}

/// Whether the server's damage goes into the garage (spec §14 Phase 12
/// Q6): never in captures (scripted runs) or with `--no-hearts` (the
/// kiosk / show mode); from local and remote servers alike.
pub fn keeps_damage(capture: bool, no_hearts: bool) -> bool {
    !capture && !no_hearts
}

/// The same phone budget for the workshop in a ride and in its own page.
/// The renderer already uses this limit on WebGL 2, including on desktops.
fn picture_budget(
    quality: Option<Res<crate::quality::QualityContext>>,
    thumbs: Option<ResMut<ocw_render::thumbs::Thumbnails>>,
) {
    if let Some(q) = quality
        && (q.device.ios || q.device.handheld())
        && let Some(mut thumbs) = thumbs
    {
        thumbs.cache.set_cap(ocw_render::thumbs::CACHE_SIZE_GL);
    }
}

impl Plugin for WorkshopPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PageNavigation>()
            .add_systems(Startup, picture_budget);
        if !app.is_plugin_added::<WorkshopCorePlugin>() {
            app.add_plugins(WorkshopCorePlugin);
        }
        // The rider's portrait, `portrait` (spec 9.2.1 P1; both apps).
        if !app.is_plugin_added::<crate::portrait::PortraitCommandPlugin>() {
            app.add_plugins(crate::portrait::PortraitCommandPlugin);
        }
        // Ride locally rides in Training mode (spec 3.2.4 Q4): its own
        // garage, everything free. Campaign mode (postponed) will use the
        // wallet with its hearts.
        let training = app.world().get_resource::<PlayMode>() == Some(&PlayMode::Training);
        // The app's wallet folder (none: in memory – the browser, tests).
        // The browser's workshop app: the page's storage (spec 4Q).
        let store = app.world().get_resource::<wallet::WalletStore>().cloned();
        let (mut wallet, warnings) = match (host(app.world()).wallet_dir)() {
            _ if store.is_some() => Wallet::load_texts(store.as_ref().expect("checked")),
            Some(dir) if training => Wallet::load(&dir.join(wallet::TRAINING_DIR)),
            Some(dir) => Wallet::load(&dir),
            None => (Wallet::in_memory(), Vec::new()),
        };
        wallet.training = training;
        for w in warnings {
            warn!("workshop: {w}");
        }
        app.init_resource::<decor::WallPhotos>()
            .init_resource::<decor::WorkshopDecor>()
            // The decoration's size follows the quality and the window
            // (4Q, the phone's memory).
            .add_systems(Update, refit_decor);
        let mut state = WorkshopState::new(wallet);
        let (name, bike) = rider(app.world());
        // The kit's colours live with the garage (spec 4C): also for the
        // default rider, who has no rider profile to keep them.
        let colours = state.wallet.garage(&name, bike).kit_colours.clone();
        if let Some(c) = colours
            && let Some(mut r) = app.world_mut().get_resource_mut::<RiderProfiles>()
        {
            let mut l = r.riding.look();
            c.apply(&mut l.design);
            // The race number too, for a rider without a profile (else the
            // profile's own is the one).
            if r.riders.find(&name).is_none()
                && let Some(n) = c.race_number
            {
                l.design.number = n;
                l.design = l.design.validated();
            }
            r.riding.set_look(l);
        }
        app.insert_resource(state)
            .init_resource::<RideNow>()
            // (Both are there in the apps; headless tests may lack them.)
            .init_resource::<InputContext>()
            .add_message::<TouchInput>()
            .add_systems(
                Update,
                (
                    // The start room is this scene (spec 3.2.8).
                    crate::room::keep_open,
                    read_ride,
                    follow_account,
                    note_signed_out,
                    earn_hearts,
                    keep_damage,
                    workshop_input,
                    write_ride,
                    write_view,
                )
                    .chain()
                    // The markers are placed from this frame's view.
                    .before(ocw_render::workshop::WorkshopDrawSet),
            );
        register_commands(app);
        crate::rider_commands::register_own(app);
        register_apply(app);
    }
}

/// Console lines of the scene's actions (scripts, scenes, tests).
const ACTIONS: [&str; 25] = [
    "room",
    "photos",
    "station",
    "bench",
    "plus",
    "open",
    "close",
    "left",
    "right",
    "up",
    "down",
    "select",
    "back",
    "slot-next",
    "slot-prev",
    "compare",
    "action",
    "press",
    "digit",
    "reset",
    "orbit",
    "zoom",
    "mirror",
    "dressing",
    "ride",
];

/// The open panel says `offer` – the page's box, the list above its rows –;
/// without a panel the room does (`in_room`), but never the start room's
/// wall.
fn tell(world: &mut World, offer: Offer, in_room: bool) {
    let mut s = world.resource_mut::<WorkshopState>();
    let Some(w) = &mut s.scene else { return };
    if w.page.is_some() {
        s.offer = Some(offer);
    } else if in_room && !w.view().at_wall() {
        w.caption = Some(offer.said);
    }
}

/// What a change did, in the open page's box ("Sold for …").
fn say_on_page(world: &mut World, said: &str, in_room: bool) {
    let training = world.resource::<WorkshopState>().wallet.training;
    // (Training mode knows no hearts.)
    let said = if training {
        let l = said.split(" for ").next().unwrap_or(said);
        l.replacen("sold", "removed", 1)
    } else {
        said.replacen("; balance ", ", you have ", 1)
    };
    let mut c = said.chars();
    let said = c
        .next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect());
    tell(world, Offer::said(said), in_room);
}

/// Why a change did not happen, in the open page's box.
fn refuse_on_page(world: &mut World, why: &str, in_room: bool) {
    let offer = Offer {
        refused: true,
        // (Without an answer nobody knows.)
        ..Offer::said(if why == ocw_account_api::once::NO_ANSWER {
            why.into()
        } else {
            format!("Not done: {why}")
        })
    };
    tell(world, offer, in_room);
}

/// The rows by their names on the console ("saddle-pedals", "saddle"); a
/// part's name opens the page it is on, at its choices ("tyres").
fn row_named(name: &str) -> Option<(order::RowId, Option<order::GroupId>)> {
    rows_all()
        .find(|r| picker::slug(r.name()) == name || format!("{r:?}").to_lowercase() == name)
        .map(|r| (r, None))
        .or_else(|| {
            let (row, group) = pages::row_of_part(ocw_assets::parts::Slot::parse(name)?);
            Some((row, Some(group)))
        })
}

fn rows_all() -> impl Iterator<Item = order::RowId> {
    order::Tab::ALL
        .into_iter()
        .flat_map(|t| t.rows(order::Answers::default()).iter().copied())
        .filter(|r| r.opens().is_none())
}

fn page_names() -> Vec<String> {
    let tabs = order::Tab::ALL.into_iter().map(|t| t.name().to_lowercase());
    rows_all()
        .flat_map(|r| [picker::slug(r.name()), format!("{r:?}").to_lowercase()])
        .chain(tabs)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop")
            .about("Open, close or drive the workshop scene (menu: Workshop)")
            .arg(
                Arg::new("action")
                    .value_parser(ACTIONS)
                    .default_value("open"),
            )
            .arg(
                Arg::new("amount")
                    .help("orbit: degrees to turn; zoom: steps closer (negative: away); press: the open page's choice (0 the first); digit: 0 to 9 for the race number")
                    .allow_negative_numbers(true)
                    .value_parser(clap::value_parser!(f32)),
            ),
        |world, m| {
            // (Looking is for everyone; what changes something asks.)
            let action = m.get_one::<String>("action").map_or("open", String::as_str);
            match action {
                "open" => open(world),
                "close" => {
                    let mut s = world.resource_mut::<WorkshopState>();
                    if s.scene.is_none() {
                        return Err("the workshop is not open".into());
                    }
                    s.queued.push(Act::BackButton);
                    // Back until it leaves (at most the room, a question, the
                    // keys, the page, the list).
                    s.queued.extend([Act::Back; 5]);
                    Ok(String::new())
                }
                a => {
                    let act = match a {
                        "left" => Act::Left,
                        "right" => Act::Right,
                        "up" => Act::Up,
                        "down" => Act::Down,
                        "select" => Act::Confirm,
                        "back" => Act::Back,
                        "slot-next" => Act::SlotNext,
                        "slot-prev" => Act::SlotPrev,
                        // (Two parts are compared one after the other, 4T.)
                        "compare" => return Ok(String::new()),
                        "action" => Act::Action,
                        // A press on the open list's row / a digit typed
                        // (scripts).
                        "press" => Act::PressNth(
                            m.get_one::<f32>("amount").copied().unwrap_or(0.0) as usize
                        ),
                        "digit" => Act::Digit(
                            (m.get_one::<f32>("amount").copied().unwrap_or(0.0) as u8).min(9),
                        ),
                        "reset" => Act::ResetView,
                        // The stations of the old room (1 overview, 2 wall,
                        // 3 stand, 4 bench, 5 mirror) and its corners by
                        // name: where what was there is now (scripts).
                        "bench" | "plus" => Act::Catalogue,
                        "station" => match m.get_one::<f32>("amount").map_or(1, |n| *n as i32) {
                            ..=2 => Act::Room,
                            3 => Act::OpenTab(order::Tab::Bike),
                            4 => Act::Catalogue,
                            _ => Act::OpenTab(order::Tab::Clothes),
                        },
                        "mirror" | "dressing" => Act::OpenTab(order::Tab::Clothes),
                        "room" => Act::Room,
                        "zoom" => {
                            Act::Zoom(m.get_one::<f32>("amount").copied().unwrap_or(3.0))
                        }
                        "photos" => Act::PhotoWall,
                        // The garage door's "Go Ride! 🚴🏻".
                        "ride" => Act::GoRide,
                        _ => {
                            let deg = m.get_one::<f32>("amount").copied().unwrap_or(30.0);
                            Act::Orbit(Vec2::new(deg.to_radians(), 0.0), 0.0)
                        }
                    };
                    let mut s = world.resource_mut::<WorkshopState>();
                    if s.scene.is_none() {
                        return Err("the workshop is not open (workshop open)".into());
                    }
                    s.queued.push(act);
                    Ok(String::new())
                }
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.dress")
            .about("The dressing room's old names: opens what is there now – a tab (character, head, face, torso, hands, legs, feet, try-on) and one of its slots (e.g. jersey, jersey-designs, socks, glasses); opens the workshop first; no tab: what is open")
            .arg(Arg::new("tab"))
            .arg(Arg::new("slot")),
        |world, m| {
            let Some(tab) = m.get_one::<String>("tab").map(String::as_str) else {
                let s = world.resource::<WorkshopState>();
                return Ok(match &s.scene {
                    Some(w) if w.dressing() => {
                        match w.page.as_ref().map(|o| (o.tab.name(), o.row)) {
                            Some((_, Some(row))) => {
                                format!("dressing room: {} (open)", row.name())
                            }
                            Some((tab, None)) => format!("dressing room: {tab}"),
                            None => "dressing room: on the bike".into(),
                        }
                    }
                    _ => "the dressing room is not open".into(),
                });
            };
            let section = picker::Section::parse(tab).ok_or_else(|| {
                format!(
                    "no tab {tab:?}: {}",
                    picker::Section::ALL
                        .map(|s| picker::slug(s.name()))
                        .join(", ")
                )
            })?;
            let slot = match m.get_one::<String>("slot") {
                Some(name) => {
                    let s = picker::MirrorSlot::parse(name)
                        .filter(|s| section.slots().contains(s));
                    Some(s.ok_or_else(|| {
                        format!(
                            "no slot {name:?} in {}: {}",
                            section.name(),
                            section
                                .slots()
                                .iter()
                                .map(|s| picker::slug(s.name()))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })?)
                }
                None => None,
            };
            if world.resource::<WorkshopState>().scene.is_none() {
                open(world)?;
            }
            let mut s = world.resource_mut::<WorkshopState>();
            let slot = slot.or_else(|| section.slots().first().copied());
            let Some(slot) = slot.filter(|s| *s != picker::MirrorSlot::TryOn) else {
                // The rider on the stand's bike.
                s.queued.extend([
                    Act::OpenTab(order::Tab::Clothes),
                    Act::Press(Target::OnBike),
                ]);
                return Ok("dressing room: on the bike".into());
            };
            let (row, group) = pages::row_of_slot(slot);
            s.queued.push(Act::OpenRow(row, Some(group)));
            Ok(format!("dressing room: {} – {}", row.name(), slot.name()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.decor")
            .about("The workshop's decoration (spec 14 Phase 4, 4P): items, posters, photos, triangles, draw calls, the atlases and their pixel hashes, the posters' font"),
        |world, _| {
            let s = world
                .get_resource::<ocw_render::workshop_decor::DecorStats>()
                .cloned()
                .unwrap_or_default();
            if s.items == 0 {
                return Err("the workshop is not open (workshop open)".into());
            }
            let hash = |h: Option<u64>| h.map_or_else(|| "drawing".to_owned(), |h| format!("{h:016x}"));
            Ok(format!(
                "decor: {} items, {} posters, {} photos, {} triangles, {} draw calls, atlases {} px ({:.1} MiB), posters {}, photos {}, font {}",
                s.items,
                s.posters,
                s.photos,
                s.triangles,
                s.draws,
                s.atlas,
                s.texture_mib,
                hash(s.poster_hash),
                hash(s.photo_hash),
                s.font
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.ride_window")
            .about("The small live ride window in the workshop")
            .arg(Arg::new("on").value_parser(["on", "off"]).required(true)),
        |world, m| {
            let on = m.get_one::<String>("on").is_some_and(|v| v == "on");
            world.resource_mut::<WorkshopState>().ride_window = on;
            Ok(format!("ride window {}", if on { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.mirror")
            .about("The mirror's reflection in the changing corner (off: a direct front view, for slow graphics)")
            .arg(Arg::new("on").value_parser(["on", "off"]).required(true)),
        |world, m| {
            let on = m.get_one::<String>("on").is_some_and(|v| v == "on");
            let mut s = world.resource_mut::<WorkshopState>();
            s.mirror = on;
            Ok(format!(
                "mirror {}",
                if on { "reflection on" } else { "off: front view" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        kit_design_command(),
        |world, m| {
            locked(world)?;
            let mut l = crate::profiles::local_rider(world).look();
            let before = l;
            apply_design_args(&mut l, m);
            if l != before {
                set_look(world, l)?;
                if world.resource::<WorkshopState>().scene.is_none() {
                    apply_bike(world);
                }
            }
            Ok(design_summary(&l))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        // One definition for both apps (spec §14 Phase 4, 4N; B6).
        crate::character::command(),
        |world, m| {
            locked(world)?;
            let rider = crate::profiles::local_rider(world);
            let mut c = rider.character();
            let before = c;
            crate::character::apply(&mut c, m, rider.weight_kg, rider.height_cm)?;
            // Free glasses chosen: a worn pair of cycling glasses comes off
            // (4C; it stays owned).
            if m.contains_id("glasses") {
                take_off(world, Slot::Glasses)?;
            }
            // And a fixed lens colour takes the self-tinting lens off.
            if m.contains_id("lens") {
                take_off(world, Slot::Lens)?;
            }
            if c == before {
                return Ok(c.summary());
            }
            set_character(world, c)?;
            if world.resource::<WorkshopState>().scene.is_none() {
                apply_bike(world);
            }
            Ok(c.summary())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("hearts").about("Your hearts balance and the last ledger entries"),
        |world, _| {
            let (name, _) = rider(world);
            let s = world.resource::<WorkshopState>();
            let mut out = format!(
                "{name}: {} (1 per 10 kJ, 1 per 20 m climbed)",
                hearts(s.wallet.balance(&name))
            );
            for e in s.wallet.history(&name, 5) {
                out.push_str(&format!(
                    "\n  {}  {:>+6}  {} {}",
                    e.t, e.delta, e.reason, e.reference
                ));
            }
            Ok(out)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("hearts.grant")
            .about("Grant hearts (tests and screenshots; local server only)")
            .arg(
                Arg::new("n")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(clap::value_parser!(i64)),
            ),
        |world, m| {
            locked(world)?;
            not_with_account(world, "hearts.grant")?;
            let n = *m.get_one::<i64>("n").expect("required");
            let (name, bike) = rider(world);
            let mut s = world.resource_mut::<WorkshopState>();
            s.wallet.garage(&name, bike);
            s.wallet.grant(&name, n);
            s.save()?;
            Ok(format!("balance {}", hearts(s.wallet.balance(&name))))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.page")
            .about("Open a page of the workshop (e.g. wheels, jersey, hair, my-bikes) or a tab's list (bike, clothes, rider); --choose presses one of its choices, --more unfolds the rest")
            .arg(Arg::new("page").required(true))
            .arg(
                Arg::new("choose")
                    .long("choose")
                    .action(ArgAction::Append)
                    .help("a part's id, a name on the page, or yes / no / undo / sell / value / list"),
            )
            .arg(
                Arg::new("more")
                    .long("more")
                    .action(ArgAction::SetTrue),
            ),
        |world, m| {
            let name = m.get_one::<String>("page").expect("required");
            if world.resource::<WorkshopState>().scene.is_none() {
                open_scene(world, false)?;
            }
            let mut s = world.resource_mut::<WorkshopState>();
            let tab = order::Tab::ALL
                .into_iter()
                .find(|t| t.name().to_lowercase() == *name);
            s.queued.push(match tab {
                Some(t) => Act::OpenTab(t),
                None => {
                    let (row, group) = row_named(name)
                        .ok_or_else(|| format!("no page {name}: {}", page_names().join(", ")))?;
                    Act::OpenRow(row, group)
                }
            });
            if m.get_flag("more") {
                s.queued.push(Act::Press(Target::More));
            }
            for c in m.get_many::<String>("choose").into_iter().flatten() {
                s.wanted.push_back(c.to_lowercase());
            }
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.parts")
            .about("The catalogue's parts that fit the bike (all slots, or one)")
            .arg(Arg::new("slot").value_parser(Slot::ALL.map(|s| s.id())))
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            let (name, _) = rider(world);
            let s = world.resource::<WorkshopState>();
            let g = s.wallet.get(&name).ok_or("no garage")?;
            let bike = bike_arg(g, m)?;
            let slots: Vec<Slot> = match m.get_one::<String>("slot") {
                Some(id) => Slot::parse(id).into_iter().collect(),
                None => Slot::ALL
                    .into_iter()
                    .filter(|s| *s != Slot::Paint)
                    .collect(),
            };
            let mut out = format!("{} – {}", bike.name(), hearts(s.wallet.balance(&name)));
            for slot in slots {
                for r in picker::rows(cat(), g, bike, slot) {
                    let (left, right, _) = picker::row_text(cat(), &r, s.wallet.balance(&name));
                    out.push_str(&format!(
                        "\n{:<12} {:<34} {left} – {right}",
                        slot.id(),
                        r.part.as_deref().unwrap_or("")
                    ));
                }
            }
            Ok(out)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.buy")
            .about("Buy a part with hearts and fit it (default: the bike on the stand)")
            .arg(Arg::new("part").required(true))
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            locked(world)?;
            let part = m.get_one::<String>("part").expect("required").clone();
            if let Some(r) = via_account(world, "buying", false, |g| {
                Ok(Action::BuyPart {
                    bike: bike_arg(g, m)?.id.clone(),
                    part: part.clone(),
                })
            }) {
                return r;
            }
            let mut bought = None;
            let said = garage_op(world, m, |w, name, bike| {
                let before = w.balance(name);
                let (r, undo) = w.buy_with_undo(cat(), name, bike, &part)?;
                let kit = cat().get(&part).is_some_and(|p| p.slot.is_kit());
                bought = undo.filter(|_| !w.training).map(|undo| Offer {
                    undo: Some(undo),
                    ..Offer::said(order::bought(kit, before, r.balance))
                });
                // A free kit item (spec 4C *Free kit items*): taken, worn.
                if let Some(p) = cat().get(&part).filter(|p| p.free) {
                    return Ok(format!("wearing the {} (free)", p.name));
                }
                let with = if r.fitted.is_empty() {
                    String::new()
                } else {
                    format!(", fitted with its {}", r.fitted.join(", "))
                };
                Ok(format!(
                    "bought {} for {}{with}; balance {}",
                    cat().get(&part).map_or(part.as_str(), |p| p.name.as_str()),
                    hearts(i64::from(r.paid)),
                    hearts(r.balance)
                ))
            })?;
            world.resource_mut::<WorkshopState>().offer = bought;
            Ok(said)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.undo")
            .about("Take the last purchase back: all of its price, and the old parts on again (offered until the page is left)"),
        |world, _| {
            locked(world)?;
            let mut s = world.resource_mut::<WorkshopState>();
            let undo = s
                .offer
                .take()
                .and_then(|o| o.undo)
                .ok_or("there is no purchase to undo")?;
            let paid = match s.wallet.undo(&undo) {
                Ok(paid) => paid,
                Err(e) => {
                    refuse_on_page(world, &e, false);
                    return Err(e);
                }
            };
            s.save()?;
            let now = hearts(s.wallet.balance(&undo.rider));
            if s.scene.is_none() {
                apply_bike(world);
            }
            let said = format!("undone: {} back; balance {now}", hearts(i64::from(paid)));
            say_on_page(world, &said, false);
            Ok(said)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.equip")
            .about("Fit an owned part (item number) on a bike")
            .arg(
                Arg::new("item")
                    .required(true)
                    .value_parser(clap::value_parser!(u32)),
            )
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            locked(world)?;
            let item = *m.get_one::<u32>("item").expect("required");
            if let Some(r) = via_account(world, "fitting", false, |g| {
                Ok(Action::Equip {
                    bike: bike_arg(g, m)?.id.clone(),
                    item,
                })
            }) {
                return r;
            }
            garage_op(world, m, |w, name, bike| w.equip(cat(), name, bike, item))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.unequip")
            .about("Back to the slot's base part; the part goes to the spares")
            .arg(
                Arg::new("slot")
                    .required(true)
                    .value_parser(Slot::ALL.map(|s| s.id())),
            )
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            locked(world)?;
            let slot = Slot::parse(m.get_one::<String>("slot").expect("required")).expect("parsed");
            if let Some(r) = via_account(world, "taking it off", false, |g| {
                Ok(Action::Unequip {
                    bike: bike_arg(g, m)?.id.clone(),
                    slot: slot.id().into(),
                })
            }) {
                return r;
            }
            garage_op(world, m, |w, name, bike| {
                Ok(match w.unequip(name, bike, slot)? {
                    Some(i) => format!("item {i} is a spare part now"),
                    None => "the base part is on already".into(),
                })
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.sell")
            .about("Sell an owned part: the full price before its first ride, half after")
            .arg(
                Arg::new("item")
                    .required(true)
                    .value_parser(clap::value_parser!(u32)),
            ),
        |world, m| {
            locked(world)?;
            let item = *m.get_one::<u32>("item").expect("required");
            if let Some(r) = via_account(world, "selling", false, |_| Ok(Action::Sell { item })) {
                return r;
            }
            let said = garage_op(world, m, |w, name, _| {
                let refund = w.sell(name, item)?;
                Ok(format!(
                    "sold for {}; balance {}",
                    hearts(i64::from(refund)),
                    hearts(w.balance(name))
                ))
            })?;
            say_on_page(world, &said, false);
            Ok(said)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.repair")
            .about("Repair a damaged part (or all) for hearts: ceil(price x (1 - condition) x 0.3)")
            .arg(
                Arg::new("part").required(true).value_parser(
                    ocw_sim::damage::Part::ALL
                        .map(|p| p.id())
                        .into_iter()
                        .chain(["all"])
                        .collect::<Vec<_>>(),
                ),
            )
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            locked(world)?;
            let part = m.get_one::<String>("part").expect("required").clone();
            // Signed in: the account repairs (its price, 4O part 4).
            if let Some(r) = via_account(world, "repairing", false, |g| {
                Ok(Action::Repair {
                    bike: bike_arg(g, m)?.id.clone(),
                    part: (part != "all").then(|| part.clone()),
                })
            }) {
                return r;
            }
            let said = garage_op(world, m, |w, name, bike| {
                if part == "all" {
                    let (paid, n) = w.repair_all(cat(), name, bike)?;
                    return Ok(format!(
                        "repaired {n} part{} for {}; balance {}",
                        if n == 1 { "" } else { "s" },
                        hearts(i64::from(paid)),
                        hearts(w.balance(name))
                    ));
                }
                let p = ocw_sim::damage::Part::from_id(&part).expect("parsed");
                let paid = w.repair(cat(), name, bike, p)?;
                Ok(format!(
                    "repaired the {} for {}; balance {}",
                    p.label(),
                    hearts(i64::from(paid)),
                    hearts(w.balance(name))
                ))
            })?;
            say_on_page(world, &said, false);
            Ok(said)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("workshop.damage")
            .about("Set a part's condition in the garage (rider: the injury; tests and screenshots)")
            .arg(
                Arg::new("part").required(true).value_parser(
                    ocw_sim::damage::Part::ALL
                        .map(|p| p.id())
                        .into_iter()
                        .chain(["rider"])
                        .collect::<Vec<_>>(),
                ),
            )
            .arg(
                Arg::new("percent")
                    .required(true)
                    .value_parser(clap::value_parser!(f64)),
            )
            .arg(Arg::new("bike").long("bike")),
        |world, m| {
            locked(world)?;
            let part = m.get_one::<String>("part").expect("required").clone();
            not_with_account(world, "workshop.damage")?;
            let c = (m.get_one::<f64>("percent").expect("required") / 100.0).clamp(0.0, 1.0);
            garage_op(world, m, |w, name, bike| {
                let now = w.clock();
                let g = w.get(name).ok_or("no garage")?;
                let b = g.bike(bike).ok_or("no such bike")?;
                let mut kept = ocw_client::damage::Carried {
                    rider: g.rider_condition(now),
                    parts: b.conditions(),
                    at_unix: now,
                };
                match ocw_sim::damage::Part::from_id(&part) {
                    Some(p) => kept.parts[p.index()] = c,
                    None => kept.rider = c,
                }
                w.keep_damage(name, bike, &kept);
                Ok(format!("{part} {:.0} %", c * 100.0))
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.paint")
            .about("Paint a bike's frame (#RRGGBB, carbon: bare carbon under a clear coat, newkit: the \"newk it\" livery on a road frame, or default: the rider's frame colour; free)")
            .arg(Arg::new("colour").required(true))
            .arg(Arg::new("bike").long("bike"))
            .arg(
                Arg::new("own")
                    .long("own")
                    .action(ArgAction::SetTrue)
                    .conflicts_with("bike")
                    .help("Your own colour (#RRGGBB): every bike without a paint of its own has it"),
            ),
        |world, m| {
            locked(world)?;
            let c = m.get_one::<String>("colour").expect("required");
            let colour = match c.as_str() {
                "default" => None,
                "carbon" => Some(ocw_core::bike::BARE_CARBON),
                "newkit" => Some(ocw_core::bike::NEWKIT_LIVERY),
                v => Some(Rgb::parse(v).ok_or_else(|| format!("not a colour: {v} (#RRGGBB)"))?),
            };
            if m.get_flag("own") {
                let frame = colour.filter(|_| c.starts_with('#'));
                let frame = frame.ok_or("your own colour is a colour (#RRGGBB)")?;
                let l = crate::profiles::local_rider(world).look();
                set_look(world, RiderLook { frame, ..l })?;
                if world.resource::<WorkshopState>().scene.is_none() {
                    apply_bike(world);
                }
                return Ok(format!("your colour is {frame}"));
            }
            if let Some(r) = via_account(world, "painting", true, |g| {
                Ok(Action::Paint {
                    bike: bike_arg(g, m)?.id.clone(),
                    colour: colour.map(|c| c.to_string()),
                })
            }) {
                return r;
            }
            garage_op(world, m, |w, name, bike| {
                w.paint(name, bike, colour)?;
                Ok(format!(
                    "{bike} painted {}",
                    colour.map_or("in the rider's colour".to_string(), |c| c.to_string())
                ))
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bikes.list").about("The bikes in your garage"),
        |world, _| {
            let (name, _) = rider(world);
            let s = world.resource::<WorkshopState>();
            let g = s.wallet.get(&name).ok_or("no garage")?;
            Ok(g.bikes
                .iter()
                .map(|b| {
                    format!(
                        "{} {:<14} {:<24} {:.2} kg, {} parts{}",
                        if b.id == g.active { "*" } else { " " },
                        b.id,
                        g.label(cat(), b),
                        bike_kg(g, b),
                        g.part_ids(b).len(),
                        if b.starter { ", starter bike" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bikes.select")
            .about("Put a bike on the stand: the one you ride (applies when the workshop closes)")
            .arg(Arg::new("bike").required(true))
            .arg(
                Arg::new("now")
                    .long("now")
                    .action(ArgAction::SetTrue)
                    .help("apply at once (outside the workshop)"),
            ),
        |world, m| {
            locked(world)?;
            let id = m.get_one::<String>("bike").expect("required").clone();
            if let Some(r) = via_account(world, "selecting", true, |_| Ok(Action::Select { bike: id.clone() })) {
                return r;
            }
            let (name, _) = rider(world);
            let profile = {
                let mut s = world.resource_mut::<WorkshopState>();
                s.wallet.select(&name, &id)?;
                s.save()?;
                s.wallet
                    .get(&name)
                    .and_then(|g| g.bike(&id))
                    .map(|b| b.profile())
            };
            let profile = profile.unwrap_or_default();
            // The rider profile rides it from now on (riders.toml).
            let has_profile = world
                .get_resource::<RiderProfiles>()
                .is_some_and(|r| r.riders.find(&name).is_some());
            if has_profile {
                world
                    .resource_mut::<ConsoleState>()
                    .queue(format!("riders.edit \"{name}\" --bike {}", profile.id()));
            }
            let open = world.resource::<WorkshopState>().scene.is_some();
            if m.get_flag("now") || !open {
                apply_bike(world);
            }
            Ok(format!("{} on the stand", profile.name()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bikes.buy")
            .about("Buy a frameset as a new bike on a new hook (base parts; --with: a complete build at the sum of the prices)")
            .arg(Arg::new("frame").required(true))
            .arg(
                Arg::new("with")
                    .long("with")
                    .action(ArgAction::Append)
                    .value_name("PART")
                    .help("A part bought with it (groupset, wheels …)"),
            ),
        |world, m| {
            locked(world)?;
            let frame = m.get_one::<String>("frame").expect("required").clone();
            let with: Vec<String> = m
                .get_many::<String>("with")
                .map(|v| v.cloned().collect())
                .unwrap_or_default();
            if let Some(r) = via_account(world, "buying the bike", false, |_| {
                Ok(Action::BuyBike {
                    frame: frame.clone(),
                    with: with.clone(),
                })
            }) {
                return r;
            }
            let (name, bike) = rider(world);
            let mut s = world.resource_mut::<WorkshopState>();
            s.wallet.garage(&name, bike);
            let r = s.wallet.buy_bike(cat(), &name, &frame, &with)?;
            s.save()?;
            let label = s
                .wallet
                .get(&name)
                .and_then(|g| g.bike(&r.bike).map(|b| g.label(cat(), b)))
                .unwrap_or_else(|| r.bike.clone());
            let fitted = if r.fitted.is_empty() {
                String::new()
            } else {
                format!(", with the {}", r.fitted.join(", "))
            };
            let said = format!("the {label} hangs on a new hook{fitted}");
            say_on_page(world, &said, false);
            Ok(format!(
                "bought the {label} ({}) for {}{fitted}; it hangs on a new hook; balance {}",
                r.bike,
                hearts(i64::from(r.paid)),
                hearts(r.balance)
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bikes.sell")
            .about("Sell a bike bought at the bench: the frameset's and its parts' refunds (not a starter bike, not the last)")
            .arg(Arg::new("bike").required(true)),
        |world, m| {
            locked(world)?;
            let id = m.get_one::<String>("bike").expect("required").clone();
            if let Some(r) = via_account(world, "selling the bike", true, |_| Ok(Action::SellBike { bike: id.clone() })) {
                return r;
            }
            let (name, bike) = rider(world);
            let was_active = {
                let mut s = world.resource_mut::<WorkshopState>();
                s.wallet.garage(&name, bike);
                let active = s.wallet.get(&name).is_some_and(|g| g.active == id);
                let refund = s.wallet.sell_bike(&name, &id)?;
                s.save()?;
                (active, refund)
            };
            let (active, refund) = was_active;
            // The stand's bike sold: the next one is ridden.
            if active && world.resource::<WorkshopState>().scene.is_none() {
                apply_bike(world);
            }
            let balance = world.resource::<WorkshopState>().wallet.balance(&name);
            let said = format!(
                "sold for {}; balance {}",
                hearts(i64::from(refund)),
                hearts(balance)
            );
            say_on_page(world, &said, false);
            Ok(format!("{id}: {said}"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bikes.hang")
            .about("Hang a spare frameset (item number) on a new hook as a bike with the base parts")
            .arg(
                Arg::new("item")
                    .required(true)
                    .value_parser(clap::value_parser!(u32)),
            ),
        |world, m| {
            locked(world)?;
            let item = *m.get_one::<u32>("item").expect("required");
            not_with_account(world, "bikes.hang")?;
            let (name, bike) = rider(world);
            let mut s = world.resource_mut::<WorkshopState>();
            s.wallet.garage(&name, bike);
            let id = s.wallet.hang_frame(cat(), &name, item)?;
            s.save()?;
            say_on_page(world, "it hangs on a new hook", false);
            Ok(format!("{id} hangs on a new hook"))
        },
    ));
}

/// `kit.design`: the jersey designer's console form (spec §14 Phase 8 T6).
fn kit_design_command() -> Command {
    let colour = |s: &str| Rgb::parse(s).ok_or_else(|| format!("{s:?} is not a colour #RRGGBB"));
    // A colour, or the word that means "none" for this option.
    let opt_colour = |none: &'static str| {
        move |s: &str| -> Result<Option<Rgb>, String> {
            if s.eq_ignore_ascii_case(none) {
                Ok(None)
            } else {
                Rgb::parse(s)
                    .map(Some)
                    .ok_or_else(|| format!("{s:?} is neither a colour #RRGGBB nor {none}"))
            }
        }
    };
    let finish =
        |s: &str| ocw_core::Finish::parse(s).ok_or_else(|| format!("{s:?}: gloss or matte"));
    let mut c = Command::new("kit.design")
        .about("The jersey designer (free): pattern, colours, race number, kit colours, finishes (no options: the current design)")
        .arg(
            Arg::new("pattern")
                .long("pattern")
                .value_parser(|s: &str| {
                    ocw_core::KitPattern::parse(s).ok_or_else(|| {
                        "plain, band, sash, stripes, chevrons, gradient or newkit".to_string()
                    })
                })
                .help("plain, band, sash, stripes, chevrons, gradient, newkit (the newk.it kit: its colours and the rider's name)"),
        )
        .arg(
            Arg::new("jersey")
                .long("jersey")
                .value_name("#RRGGBB")
                .value_parser(colour)
                .help("First (main) colour"),
        )
        .arg(
            Arg::new("second")
                .long("second")
                .value_name("#RRGGBB|auto")
                .value_parser(opt_colour("auto"))
                .help("The pattern's colour (auto: white on dark, black on light)"),
        )
        .arg(
            Arg::new("third")
                .long("third")
                .value_name("#RRGGBB|none")
                .value_parser(opt_colour("none"))
                .help("A third colour (none: two colours)"),
        )
        .arg(
            Arg::new("number")
                .long("number")
                .value_name("1-999|none")
                .value_parser(|s: &str| -> Result<u16, String> {
                    if s.eq_ignore_ascii_case("none") {
                        return Ok(0);
                    }
                    match s.parse::<u16>() {
                        Ok(n) if (1..=ocw_core::kit::MAX_RACE_NUMBER).contains(&n) => Ok(n),
                        _ => Err(format!("{s:?}: a race number 1 to 999, or none")),
                    }
                })
                .help("Race number on the back and the shorts"),
        )
        .arg(
            Arg::new("helmet_pattern")
                .long("helmet-pattern")
                .value_parser(["on", "off"])
                .help("The pattern on the helmet too"),
        )
        .arg(
            Arg::new("helmet")
                .long("helmet")
                .value_name("#RRGGBB")
                .value_parser(colour)
                .help("Helmet colour (without the pattern)"),
        );
    for (id, what) in [
        ("shorts", "Shorts"),
        ("socks", "Socks"),
        ("shoes", "Shoes"),
        ("gloves", "Gloves"),
    ] {
        c = c.arg(
            Arg::new(id)
                .long(id)
                .value_name("#RRGGBB|standard")
                .value_parser(opt_colour("standard"))
                .help(format!("{what} colour (standard: the kit's own)")),
        );
    }
    for (id, long) in [
        ("helmet_finish", "helmet-finish"),
        ("shoe_finish", "shoe-finish"),
    ] {
        c = c.arg(
            Arg::new(id)
                .long(long)
                .value_parser(finish)
                .help("gloss or matte"),
        );
    }
    c.arg(
        Arg::new("cut")
            .long("cut")
            .value_parser(|s: &str| {
                ocw_core::KitCut::parse(s).ok_or_else(|| format!("{s:?}: auto, standard or women"))
            })
            .help(
                "The kit's cut (4S F2): auto (women's on the feminine bodies), standard or women",
            ),
    )
}

/// The `kit.design` options in `m` applied to `l`.
fn apply_design_args(l: &mut RiderLook, m: &clap::ArgMatches) {
    if let Some(p) = m.get_one::<ocw_core::KitPattern>("pattern") {
        let before = l.pattern;
        l.pattern = *p;
        // The newk.it kit comes in its colours; colours given here win.
        *l = ocw_core::kit::newkit::on_pattern_change(before, *l);
    }
    if let Some(c) = m.get_one::<Rgb>("jersey") {
        l.jersey = *c;
    }
    if let Some(c) = m.get_one::<Rgb>("helmet") {
        l.helmet = *c;
    }
    let d = &mut l.design;
    for (id, field) in [
        ("second", &mut d.second),
        ("third", &mut d.third),
        ("shorts", &mut d.shorts),
        ("socks", &mut d.socks),
        ("shoes", &mut d.shoes),
        ("gloves", &mut d.gloves),
    ] {
        if let Some(v) = m.get_one::<Option<Rgb>>(id) {
            *field = *v;
        }
    }
    if let Some(n) = m.get_one::<u16>("number") {
        d.number = *n;
    }
    if let Some(v) = m.get_one::<String>("helmet_pattern") {
        d.helmet_pattern = v == "on";
    }
    if let Some(f) = m.get_one::<ocw_core::Finish>("helmet_finish") {
        d.helmet_finish = *f;
    }
    if let Some(f) = m.get_one::<ocw_core::Finish>("shoe_finish") {
        d.shoe_finish = *f;
    }
    if let Some(c) = m.get_one::<ocw_core::KitCut>("cut") {
        d.cut = *c;
    }
}

/// "Stripes, jersey #1E88E5, helmet #F2F2EE; second #FFFFFF, number 42, …".
fn design_summary(l: &RiderLook) -> String {
    format!(
        "{}, jersey {}, helmet {}; {}",
        l.pattern.name(),
        l.jersey,
        l.helmet,
        l.design.summary()
    )
}

/// Sets the riding rider's look (and the saved profile's of the same
/// name, riders.toml): colours, pattern, kit design.
fn set_look(world: &mut World, l: RiderLook) -> Result<(), String> {
    let mut p = world
        .get_resource_mut::<RiderProfiles>()
        .ok_or("no rider profiles")?;
    p.riding.set_look(l);
    let name = p.riding.name.clone();
    let saved = if let Some(i) = p.riders.find(&name) {
        p.riders.riders[i].set_look(l);
        true
    } else {
        false
    };
    if saved && p.path.is_some() {
        p.save()?;
    }
    // The kit's colours with the garage, in workshop.toml (spec 4C).
    if let Some(mut s) = world.get_resource_mut::<WorkshopState>()
        && s.wallet.set_kit_colours(&name, &l.design)
    {
        s.save()?;
    }
    Ok(())
}

/// Sets the riding rider's character (and the saved profile's of the same
/// name, riders.toml).
fn set_character(world: &mut World, c: ocw_core::Character) -> Result<(), String> {
    let mut p = world
        .get_resource_mut::<RiderProfiles>()
        .ok_or("no rider profiles")?;
    p.riding.set_character(c);
    let name = p.riding.name.clone();
    let saved = if let Some(i) = p.riders.find(&name) {
        p.riders.riders[i].set_character(c);
        true
    } else {
        false
    };
    if saved && p.path.is_some() {
        p.save()?;
    }
    Ok(())
}

/// Takes off the worn item of kit `slot` (4C: the cycling glasses, the
/// self-tinting lens), if any: into the owned items, as
/// `workshop.unequip glasses`; signed in through the account.
fn take_off(world: &mut World, slot: Slot) -> Result<(), String> {
    let (name, _) = rider(world);
    let bike = match world.resource::<WorkshopState>().wallet.get(&name) {
        Some(g) if g.kit.contains_key(slot.id()) => g.active.clone(),
        _ => return Ok(()),
    };
    if let Some(r) = via_account(world, "taking it off", false, |_| {
        Ok(Action::Unequip {
            bike: bike.clone(),
            slot: slot.id().into(),
        })
    }) {
        return r.map(|_| ());
    }
    let mut s = world.resource_mut::<WorkshopState>();
    s.wallet.unequip(&name, &bike, slot)?;
    s.offer = None;
    s.save()?;
    if s.scene.is_none() {
        apply_bike(world);
    }
    Ok(())
}

/// The bike of `--bike` (default: the active one).
fn bike_arg<'g>(g: &'g Garage, m: &clap::ArgMatches) -> Result<&'g wallet::Bike, String> {
    match m.try_get_one::<String>("bike").ok().flatten() {
        Some(id) => g
            .bike(id)
            .ok_or_else(|| format!("no bike {id} (bikes.list)")),
        None => Ok(g.active_bike()),
    }
}

/// Signed in (spec 14 Phase 4, 4O): `make` the action from the account's
/// garage and send it to the backend – answered later, never waited for
/// ([`follow_account`] applies the answer); `None`: not signed in, the
/// local wallet does it. Offline the workshop is read-only (Q20 (a)).
fn via_account(
    world: &mut World,
    what: &str,
    apply: bool,
    make: impl FnOnce(&Garage) -> Result<Action, String>,
) -> Option<Result<String, String>> {
    let (name, _) = rider(world);
    let s = world.resource::<WorkshopState>();
    let view = s.wallet.account.clone()?;
    let action = match s
        .wallet
        .get(&name)
        .ok_or_else(|| "no garage".to_string())
        .and_then(make)
    {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    if let Err(e) = ocw_account_api::offline::allowed(&action, view.online) {
        refuse_on_page(world, &e, false);
        if matches!(action, Action::Select { .. }) {
            world.resource_mut::<WorkshopState>().stand_wrong = true;
        }
        return Some(Err(e));
    }
    if world
        .resource::<WorkshopState>()
        .paying
        .values()
        .any(|a| *a == action)
    {
        return Some(Err(
            "your account has not answered yet: not sent a second time".into(),
        ));
    }
    let pays = action.moves_hearts();
    let selects = matches!(action, Action::Select { .. });
    let id = {
        let mut s = world.resource_mut::<WorkshopState>();
        // (What was said about the change before is over.)
        s.offer = None;
        s.next_action += 1;
        let id = s.next_action;
        s.pending.insert(id, apply);
        if pays {
            s.paying.insert(id, action.clone());
        }
        if selects {
            s.selecting.insert(id);
        }
        if let Some(a) = &mut s.wallet.account {
            a.pending += 1;
        }
        id
    };
    let sent = (host(world).send_action)(world, id, action);
    if !sent {
        let mut s = world.resource_mut::<WorkshopState>();
        s.pending.remove(&id);
        s.paying.remove(&id);
        s.stand_wrong |= s.selecting.remove(&id);
        return Some(Err("sign-in is not set up".into()));
    }
    Some(Ok(format!("{what}: sent to your account …")))
}

/// The browser's anonymous rider may not customise (spec 14 Phase 10
/// Q5): the workshop, the character and the garage need an account there.
pub(crate) fn locked(world: &World) -> Result<(), String> {
    let h = host(world);
    let anonymous = h.requires_account && !(h.signed_in)(world);
    if ocw_core::character::may_customize(anonymous) {
        Ok(())
    } else {
        Err(ocw_core::character::LOCKED_MIRROR.into())
    }
}

/// What the account's workshop cannot do yet (repairs, hanging a spare
/// frame, the dev commands; spec 14 Phase 4, 4O *Not yet*).
fn not_with_account(world: &World, what: &str) -> Result<(), String> {
    if world.resource::<WorkshopState>().wallet.is_account() {
        return Err(format!(
            "{what} is not available with an account yet (signed out it uses the local test wallet)"
        ));
    }
    Ok(())
}

/// Whose hearts the workshop counts: the account's, offline or connecting,
/// or the local test wallet's (spec 14 Phase 4, 4O) – said on *My bikes*
/// (4T), everywhere else stands only the number.
pub fn whose_hearts(s: &WorkshopState) -> &'static str {
    match &s.wallet.account {
        Some(a) if !a.online => "account, offline (read-only)",
        Some(a) if a.pending > 0 => "account (saving …)",
        Some(_) => "account",
        None if s.connecting => "connecting to your account …",
        None if s.wallet.training => "local",
        None => "local test wallet",
    }
}

/// Follows the sign-in (spec 14 Phase 4, 4O): signed in, the workshop is
/// the account's (the local test wallet set aside); signed out, the local
/// one again. Applies the answers of the actions sent.
///
/// Signed in, the account's workshop replaces Training mode's free garage
/// too (3.2.4 Q4 is the signed-out case): what the rider owns and earns is
/// the account's.
fn follow_account(world: &mut World) {
    let (name, _) = rider(world);
    let Some(seen) = world.get_resource::<WorkshopState>().map(|s| s.account_gen) else {
        return;
    };
    let h = host(world);
    let signed_in_now = (h.signed_in)(world);
    let upd = (h.workshop_update)(world, seen);
    let mut said = Vec::new();
    let mut page_said: Option<Result<String, String>> = None;
    // It is about hearts: said in the room too, without a panel.
    let mut in_room = false;
    let mut apply = false;
    {
        let mut s = world.resource_mut::<WorkshopState>();
        s.connecting = signed_in_now && !upd.signed_in;
        if upd.signed_in {
            if let Some(sy) = &upd.synced {
                let view = AccountView {
                    account: sy.state.account.clone(),
                    hearts: sy.state.hearts,
                    online: upd.online,
                    synced_at: sy.synced_at,
                    queued_rides: upd.queued,
                    pending: s.pending.len(),
                };
                if s.wallet.is_account() {
                    let before = s.wallet.get(&name).map(|g| g.active.clone());
                    s.wallet.account = Some(view);
                    s.wallet.adopt(&name, &sy.state);
                    apply |= s.wallet.get(&name).map(|g| g.active.clone()) != before;
                } else {
                    let w = Wallet::for_account(view, &name, &sy.state);
                    let local = std::mem::replace(&mut s.wallet, w);
                    s.local = Some(local);
                    s.offer = None;
                    said.push(format!(
                        "workshop: your account's workshop, {}{}",
                        hearts(sy.state.hearts),
                        if upd.online {
                            ""
                        } else {
                            " (offline: read-only, as last synced)"
                        }
                    ));
                    apply = true;
                }
            }
            // (Unchanged generation: nothing new from the thread – every
            // change of `online` or the queue comes with a new one.)
            s.account_gen = upd.generation;
            if let Some(sy) = upd.synced {
                s.account_state = Some(sy.state);
            }
            // The riding rider renamed (the account's rider, W5b): the
            // account's garage under the new name.
            if s.wallet.is_account()
                && s.wallet.get(&name).is_none()
                && let Some(st) = s.account_state.clone()
            {
                s.wallet.adopt(&name, &st);
                apply = true;
            }
        } else if s.wallet.is_account() && !signed_in_now {
            if let Some(local) = s.local.take() {
                s.wallet = local;
            }
            s.pending.clear();
            s.paying.clear();
            s.selecting.clear();
            s.stand_wrong = true;
            s.offer = None;
            s.quiet.clear();
            s.damage_report = None;
            s.account_state = None;
            s.account_gen = 0;
            said.push(if h.requires_account {
                "workshop: signed out".into()
            } else {
                "workshop: signed out – the local test wallet".into()
            });
            apply = true;
        }
        for a in upd.answers {
            let after = s.pending.remove(&a.id).unwrap_or(false);
            let paid = s.paying.remove(&a.id).is_some();
            if s.selecting.remove(&a.id) {
                s.stand_wrong |= a.result.is_err();
            }
            if s.quiet.remove(&a.id) {
                match a.result {
                    Ok(ans) => s.wallet.adopt_answer(&name, &ans),
                    Err(e) => debug!("workshop: the ride's damage not kept: {e}"),
                }
                continue;
            }
            match a.result {
                Ok(ans) => {
                    let had = s.wallet.account.as_ref().map(|a| a.hearts);
                    s.wallet.adopt_answer(&name, &ans);
                    let fitted = if ans.fitted.is_empty() {
                        String::new()
                    } else {
                        format!(", with the {}", ans.fitted.join(", "))
                    };
                    let done = format!("{}{fitted}", ans.message);
                    let line = format!("{done}; balance {}", hearts(ans.hearts));
                    // (A bike put on the stand costs nothing: no word of it.)
                    let free = had == Some(ans.hearts);
                    page_said = Some(Ok(if free { done } else { line.clone() }));
                    in_room = paid;
                    said.push(line);
                    apply |= after;
                }
                Err(e) => {
                    page_said = Some(Err(e.clone()));
                    in_room = paid;
                    said.push(format!("workshop: {e}"));
                }
            }
        }
        let pending = s.pending.len();
        if let Some(a) = &mut s.wallet.account {
            a.pending = pending;
        }
    }
    if !said.is_empty()
        && let Some(mut c) = world.get_resource_mut::<ConsoleState>()
    {
        for m in said {
            info!("{m}");
            c.print(m);
        }
    }
    match page_said {
        Some(Ok(l)) => say_on_page(world, &l, in_room),
        Some(Err(e)) => refuse_on_page(world, &e, in_room),
        None => {}
    }
    follow_active(&mut world.resource_mut::<WorkshopState>(), &name);
    // The ride's damage for the account, once it answers (one at a time).
    let report = {
        let mut s = world.resource_mut::<WorkshopState>();
        let online = s.wallet.account.as_ref().is_some_and(|a| a.online);
        if online && s.quiet.is_empty() {
            s.damage_report.take().map(|r| {
                s.next_action += 1;
                let id = s.next_action;
                s.pending.insert(id, false);
                s.quiet.insert(id);
                (id, r)
            })
        } else {
            None
        }
    };
    if let Some((id, r)) = report
        && !(h.send_action)(world, id, r)
    {
        let mut s = world.resource_mut::<WorkshopState>();
        s.pending.remove(&id);
        s.quiet.remove(&id);
    }
    if apply && world.resource::<WorkshopState>().scene.is_none() {
        apply_bike(world);
    }
}

/// The bike on the stand is the garage's active one, the one a ride takes:
/// also when that changed by other means than the scene's swap, and when the
/// account did not take the bike put there (refused, no answer) – unless
/// another one is on its way to it.
fn follow_active(s: &mut WorkshopState, name: &str) {
    let Some(g) = s.wallet.get(name) else { return };
    if s.active_seen.as_ref() != Some(&g.active) {
        s.active_seen = Some(g.active.clone());
        s.stand_wrong = true;
    }
    if s.stand_wrong && s.selecting.is_empty() {
        if let Some(w) = &mut s.scene {
            w.put_active_on_stand(g);
        }
        s.stand_wrong = false;
    }
}

/// Runs a garage change for the riding rider and saves the wallet.
fn garage_op(
    world: &mut World,
    m: &clap::ArgMatches,
    op: impl FnOnce(&mut Wallet, &str, &str) -> Result<String, String>,
) -> Result<String, String> {
    let (name, bike) = rider(world);
    let mut s = world.resource_mut::<WorkshopState>();
    s.wallet.garage(&name, bike);
    let id = {
        let g = s.wallet.get(&name).ok_or("no garage")?;
        bike_arg(g, m)?.id.clone()
    };
    let said = op(&mut s.wallet, &name, &id)?;
    // (The purchase before is no longer the last change.)
    s.offer = None;
    s.save()?;
    if s.scene.is_none()
        && id
            == s.wallet
                .get(&name)
                .map_or(String::new(), |g| g.active.clone())
    {
        apply_bike(world);
    }
    Ok(said)
}

/// The bike's weight (kg): the profile's bike mass with the parts'
/// differences to the base parts.
pub fn bike_kg(g: &Garage, b: &wallet::Bike) -> f64 {
    let base = b.profile().profile().bike_mass_kg;
    let delta: i64 = Slot::ALL
        .into_iter()
        .filter_map(|s| {
            let on = g.part_on(cat(), b, s)?;
            let stock = match s {
                Slot::Frame => cat().base_frame(b.profile())?,
                _ => cat().base(s, b.profile().bike())?,
            };
            Some(i64::from(on.weight_g) - i64::from(stock.weight_g))
        })
        .sum();
    base + delta as f64 / 1000.0
}

/// The value of the parts on a bike (hearts paid).
fn bike_value(g: &Garage, b: &wallet::Bike) -> u32 {
    b.parts
        .values()
        .filter_map(|i| g.item(*i))
        .map(|i| i.paid)
        .sum()
}

/// Opens the workshop over the ride, at the tab open last; in the start room,
/// whose scene is open, the camera turns there from the list's wall.
fn open(world: &mut World) -> Result<String, String> {
    let mut s = world.resource_mut::<WorkshopState>();
    let s = &mut *s;
    if s.room
        && let Some(w) = s.scene.as_mut()
    {
        if w.view().at_wall() {
            // (The camera turns there with the first frame.)
            w.open_tab(s.last_tab);
        }
        s.to_list = false;
        return Ok(String::new());
    }
    open_scene(world, true)
}

/// Whether the workshop's scene is open and is what shows: over a ride, or in
/// the start room away from the list's wall.
pub(crate) fn panel_open(world: &World) -> bool {
    world
        .get_resource::<WorkshopState>()
        .and_then(|s| s.scene.as_ref())
        .is_some_and(|w| !w.view().at_wall())
}

/// A rider of this device has another name: their garage and hearts go with
/// them. (A garage left under the new name takes the old one.) The account's
/// garage follows by itself ([`follow_account`]).
pub(crate) fn rename_garage(world: &mut World, from: &str, to: &str) -> Result<(), String> {
    let Some(mut s) = world.get_resource_mut::<WorkshopState>() else {
        return Ok(());
    };
    let s = &mut *s;
    s.offer = None;
    let wallet = s.local.as_mut().unwrap_or(&mut s.wallet);
    if wallet.is_account() || from == to {
        return Ok(());
    }
    wallet.rename_rider(from, to)
}

/// [`open`]; `fly`: with the fly-in.
fn open_scene(world: &mut World, fly: bool) -> Result<String, String> {
    let (name, bike) = rider(world);
    // The fly-in through the open side (the user, 2026-12-01), not with
    // reduced motion and not in a scripted capture (its frames are timed).
    // The start room's flight is part of a capture (the video of a start).
    let room = world.resource::<WorkshopState>().room;
    let fly = fly && !crate::access::wants_reduced_motion(world) && (room || !host(world).capture);
    // A touch-first device (a phone, a tablet) starts without a focus ring
    // (the user's iPhone, 2026-12-02: it showed until the first tap).
    let touch_first = world
        .get_resource::<crate::quality::QualityContext>()
        .is_some_and(|q| {
            // A phone's browser (iOS reports a coarse pointer only on some
            // versions): mobile with touch points counts too.
            q.device.touch_facts().touch_first()
                || q.device.ios
                || (q.device.mobile && q.device.max_touch_points > 0)
        });
    if touch_first {
        world.resource_mut::<WorkshopState>().active = ActiveInput::Touch;
    }
    let layout = {
        let mut s = world.resource_mut::<WorkshopState>();
        if s.scene.is_some() {
            return Ok("the workshop is open".into());
        }
        let g = s.wallet.garage(&name, bike).clone();
        let layout = ocw_assets::workshop::layout(g.bikes.len());
        let mut w = Workshop::open(&g, &layout);
        if s.room {
            w.at_home(&layout, fly);
            s.to_list = true;
        } else {
            w.at_panel(s.last_tab, &layout);
            if fly {
                w.fly_in(&layout);
            }
        }
        s.scene = Some(w);
        layout
    };
    let _ = layout;
    set_decor(world);
    if let Some(mut c) = crate::client_mut(world) {
        c.hold_steering();
    }
    // Signed in: the account's balance and garage fresh from the backend
    // (answered later; the cached one shows meanwhile).
    let h = host(world);
    if (h.signed_in)(world) {
        (h.sync_workshop)(world);
    }
    info!("workshop opened");
    Ok(String::new())
}

/// The start room (spec 3.2.8): the scene opens by itself, and follows who
/// rides: another rider's garage and photos when another rider is chosen
/// (without a second fly-in); the garage's active bike on the stand when it
/// changed by other means than the scene's own swap (`bikes.select`, the
/// account's garage); the bike chosen on the Riders page. So the bike on
/// the stand is the one a ride takes ([`close_for_ride`]). `fly`: with the
/// fly-in (not back from a ride).
pub(crate) fn follow_room(world: &mut World, seen: &mut Option<RoomSeen>, fly: bool) {
    let (name, profile) = rider(world);
    let open = world.resource::<WorkshopState>().scene.is_some();
    let same = seen.as_ref().filter(|o| o.name == name);
    let other = seen.is_some() && same.is_none();
    if !open || other {
        // (Renamed or chosen from the workshop: its panel stays.)
        let panel = panel_open(world);
        if other {
            info!(rider = %name, "start room: another rider");
            world.resource_mut::<WorkshopState>().scene = None;
        }
        if let Err(e) = open_scene(world, fly && !other) {
            warn!("start room: {e}");
        }
        if panel {
            let mut s = world.resource_mut::<WorkshopState>();
            let s = &mut *s;
            if let Some(w) = &mut s.scene {
                let layout = ocw_assets::workshop::layout(w.bikes.len());
                w.at_panel(s.last_tab, &layout);
                s.to_list = false;
            }
        }
    } else if let Some(o) = same {
        let mut s = world.resource_mut::<WorkshopState>();
        let s = &mut *s;
        let mut line = None;
        if let (Some(w), Some(g)) = (s.scene.as_mut(), s.wallet.get(&name)) {
            if g.active != o.active {
                w.put_active_on_stand(g);
            } else if profile != o.profile && g.active_bike().profile() != profile {
                line = g
                    .bikes
                    .iter()
                    .find(|b| b.profile() == profile)
                    .map(|b| format!("bikes.select {}", b.id));
            }
        }
        if let Some(l) = line
            && let Some(mut c) = world.get_resource_mut::<ConsoleState>()
        {
            c.queue(l);
        }
    }
    *seen = world
        .resource::<WorkshopState>()
        .wallet
        .get(&name)
        .map(|g| RoomSeen {
            active: g.active.clone(),
            name,
            profile,
        });
}

/// Who rides and on what, as the start room last showed it
/// ([`follow_room`]).
#[derive(Debug, Clone)]
pub(crate) struct RoomSeen {
    name: String,
    /// The garage's active bike (its id).
    active: String,
    /// The rider's bike.
    profile: ProfileId,
}

/// A ride starts out of the start room (spec 3.2.8): the scene closes. The
/// bike on the stand is the one ridden, whether it was changed there or
/// hung there since an earlier session: the riding rider's now, for the
/// ride's hello; `workshop.apply` then sends the server its paint too, as
/// when the workshop closes over a ride. (An anonymous browser rider has no
/// workshop: their bike stays.)
pub(crate) fn close_for_ride(world: &mut World) {
    let Some(mut s) = world.get_resource_mut::<WorkshopState>() else {
        return;
    };
    s.page_back = false;
    s.room = false;
    s.to_list = false;
    s.queued.clear();
    s.scene = None;
    s.offer = None;
    if locked(world).is_err() {
        return;
    }
    apply_bike(world);
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        c.queue("workshop.apply");
    }
}

/// Another ride starts in the same page (*Where I am*, spec 3.2.9): the
/// rider's bike and look go to its server; an anonymous browser rider has
/// none of their own.
pub fn bike_for_next_ride(world: &mut World) {
    if locked(world).is_ok()
        && let Some(mut c) = world.get_resource_mut::<ConsoleState>()
    {
        c.queue("workshop.apply");
    }
}

/// The room's decoration for the open scene, and the photo wall's photos
/// where its plan hangs them (4P W-P5).
fn set_decor(world: &mut World) {
    let d = decor_now(world);
    // The photo wall's photos where the plan hangs them (4P W-P5).
    let photos = {
        let plan = ocw_assets::workshop::decor::decor_plan(&layout_now(world), &d.0.input);
        let mut p: Vec<(usize, Vec3)> = plan
            .items
            .iter()
            .filter_map(|it| match it.kind {
                ocw_assets::workshop::decor::ItemKind::Photo { index, .. } => {
                    Some((index, it.centre))
                }
                _ => None,
            })
            .collect();
        p.sort_by_key(|x| x.0);
        p.into_iter().map(|x| x.1).collect::<Vec<_>>()
    };
    if let Some(w) = world.resource_mut::<WorkshopState>().scene.as_mut() {
        w.photos = photos;
        w.photo_sel = 0;
    }
    world.insert_resource(decor::WorkshopDecor { view: Some(d) });
}

/// Whether the room's decoration takes the small atlases (1024 px) and the
/// best 9 photos (spec 4P, Q39): Low graphics, or a window under 600
/// logical px across (a phone). `window`: the primary window's logical
/// size, if there is one.
pub fn decor_small(low: bool, window: Option<Vec2>) -> bool {
    low || window.is_some_and(|w| w.x.min(w.y) < DECOR_SMALL_BELOW_PX)
}

/// [`decor_small`]'s window limit (logical px, the window's shorter side).
pub const DECOR_SMALL_BELOW_PX: f32 = 600.0;

/// [`decor_small`] for this app now.
fn decor_small_now(world: &World) -> bool {
    let low = world
        .get_resource::<ocw_render::quality::RenderQuality>()
        .is_some_and(|q| q.0.level == ocw_render::quality::QualityLevel::Low);
    let window = world
        .iter_entities()
        .find_map(|e| e.get::<Window>().map(|w| Vec2::new(w.width(), w.height())));
    decor_small(low, window)
}

/// The decoration again when its size no longer fits (4Q, the phone's
/// memory): the quality resolved or the window's real size arrived after
/// the room opened – a phone's room then gets the small atlases, not the
/// 2048 px ones chosen for Bevy's first 1280 × 720 window.
fn refit_decor(world: &mut World) {
    let open = world
        .get_resource::<WorkshopState>()
        .is_some_and(|s| s.scene.is_some());
    let Some(have) = world
        .get_resource::<decor::WorkshopDecor>()
        .and_then(|d| d.view.as_ref().map(|v| v.0.small))
    else {
        return;
    };
    if !open {
        return;
    }
    let want = decor_small_now(world);
    if want != have {
        info!(
            "workshop: the decoration again with the {} atlases",
            if want { "small" } else { "full-size" }
        );
        set_decor(world);
    }
}

/// The open room's layout (its hooks: the garage's bikes).
fn layout_now(world: &World) -> ocw_assets::workshop::Layout {
    let n = world
        .resource::<WorkshopState>()
        .scene
        .as_ref()
        .map_or(0, |w| w.bikes.len());
    ocw_assets::workshop::layout(n)
}

/// The room's decoration as the workshop opens (spec 14 Phase 4, 4P):
/// recomputed every time, so it shows the rides and purchases since.
fn decor_now(world: &World) -> ocw_render::workshop_decor::DecorView {
    let (name, bike) = rider(world);
    let r = crate::profiles::local_rider(world);
    let look = r.look();
    let card = ocw_assets::workshop::decor::CardLook {
        jersey: look.jersey.0 & 0xFF_FFFF,
        trim: 0xF4F1EA,
        skin: r.character().skin_colour().0 & 0xFF_FFFF,
    };
    let s = world.resource::<WorkshopState>();
    let fallback;
    let g = match s.wallet.get(&name) {
        Some(g) => g,
        None => {
            fallback = wallet::Garage::starter(&name, bike);
            &fallback
        }
    };
    // A phone (a window under 600 px across) or Low graphics: the small
    // atlases and the best 9 photos (spec 4P, Q39).
    let small = decor_small_now(world);
    let now = s.wallet.clock();
    // The clock shows the game's time of day.
    let minutes = world
        .get_resource::<ocw_render::RideView>()
        .and_then(|v| v.sky.as_ref())
        .map_or(10 * 60, |s| s.sky.local.hour * 60 + s.sky.local.minute);
    let history = world
        .get_resource::<crate::history::TrainingHistory>()
        .map(|h| &h.history);
    decor::decor_view(decor::decor_data(
        &name,
        g,
        cat(),
        history,
        world.resource::<decor::WallPhotos>(),
        card,
        small,
        now,
        minutes,
    ))
}

/// Sends the active bike to the server (`BikeChange`) and makes it the
/// riding profile's bike (a ride switch keeps it).
fn apply_bike(world: &mut World) {
    let (name, _) = rider(world);
    let (bike_id, profile, paint, parts, damage) = {
        let s = world.resource::<WorkshopState>();
        let Some(g) = s.wallet.get(&name) else { return };
        let b = g.active_bike();
        // The bike's condition (Phase 12 Q6, W6): repairs and a swap reach
        // the ride with the bike.
        let damage =
            ocw_protocol::carried_damage(g.rider_condition(s.wallet.clock()), &b.conditions());
        (
            b.id.clone(),
            b.profile(),
            b.paint(),
            g.riding_ids(b),
            damage,
        )
    };
    let mut look: RiderLook = crate::profiles::local_rider(world).look();
    if let Some(p) = paint {
        look.frame = p;
    }
    if let Some(mut r) = world.get_resource_mut::<RiderProfiles>() {
        r.riding.set_bike(profile);
    }
    // The server answers with the build's effect (printed when it
    // arrives); in an event that is not over it applies after the event.
    let now = crate::client(world).is_some_and(|c| !c.bike_change_waits());
    let msg = crate::client_mut(world)
        .map(|mut c| c.change_bike_with_damage(&bike_id, profile, look, &parts, Some(damage)));
    // The ride's damage is this bike's from now on (spec §14 Phase 12 Q6).
    if now && let Some(mut s) = world.get_resource_mut::<WorkshopState>() {
        s.ride_bike = Some(bike_id.clone());
        s.last_damage = None;
    }
    if let Some(m) = msg
        && crate::send(world, m)
    {
        info!(bike = %bike_id, profile = profile.id(), parts = parts.len(), "bike change sent");
    }
}

/// What the workshop reads of the running ride each frame (through
/// [`crate::RideAccess`], the same in both apps), and what it asks of it.
#[derive(Resource, Debug, Default)]
pub struct RideNow {
    /// A ride runs.
    pub riding: bool,
    /// The hearts the server counted in this session.
    pub hearts: u32,
    /// The own rider's distance (m).
    pub distance: f64,
    /// The own rider's damage (spec 12E).
    pub damage: Option<ocw_sim::damage::Damage>,
    /// When the session started (game time, s).
    pub session_start: f64,
    /// The workshop closed: give the steering back.
    pub release_steering: bool,
}

/// Reads the ride into [`RideNow`].
fn read_ride(world: &mut World) {
    let session_start = (host(world).session_start)(world);
    let now = match crate::client(world) {
        Some(c) => RideNow {
            riding: true,
            hearts: c.server_hearts(),
            distance: c.state().distance,
            damage: c.own_damage().cloned(),
            session_start,
            release_steering: false,
        },
        None => RideNow {
            session_start,
            ..RideNow::default()
        },
    };
    world.insert_resource(now);
}

/// Hands the ride what the workshop asked of it.
fn write_ride(world: &mut World) {
    let release = std::mem::take(&mut world.resource_mut::<RideNow>().release_steering);
    if release && let Some(mut c) = crate::client_mut(world) {
        c.release_steering();
    }
}

/// Books the hearts the server credited (spec §14 Phase 4, 4E) and marks
/// the parts on the active bike as ridden.
fn earn_hearts(
    time: Res<Time>,
    host: Option<Res<WorkshopHost>>,
    ride: Res<RideNow>,
    riders: Option<Res<RiderProfiles>>,
    mut state: ResMut<WorkshopState>,
) {
    if !ride.riding {
        return;
    }
    let host = host.map(|h| *h).unwrap_or_default();
    let name = riders.map_or_else(
        || ocw_client::riders::Rider::default().name,
        |r| r.riding.name.clone(),
    );
    let start = ride.session_start;
    if state.session != start {
        // A new session: the server counts from zero.
        state.session = start;
        state.credited = 0;
        state.last_distance = None;
    }
    let total = ride.hearts;
    let earns = wallet::earns(host.local_server, host.capture, host.no_hearts);
    if total > state.credited {
        let new = total - state.credited;
        state.credited = total;
        if earns {
            state.wallet.credit(&name, new, "ride");
            state.dirty = true;
        }
    }
    // Ridden parts (refund rule): the own rider's distance.
    let d = ride.distance;
    if let Some(last) = state.last_distance {
        let step = d - last;
        if (0.0..50.0).contains(&step) && state.wallet.ride(&name, step) {
            state.dirty = true;
        }
    }
    state.last_distance = Some(d);
    state.save_in -= time.delta_secs_f64();
    if state.dirty && state.save_in <= 0.0 {
        state.save_in = 10.0;
        if let Err(e) = state.save() {
            warn!("workshop: saving the wallet: {e}");
        }
    }
}

/// Keeps the server's damage of the own rider in the garage (spec §14
/// Phase 12 Q6): the active bike's parts (not a spare bike's) and the
/// rider's injury; saved with the wallet (at most every 10 s).
fn keep_damage(
    host: Option<Res<WorkshopHost>>,
    ride: Res<RideNow>,
    riders: Option<Res<RiderProfiles>>,
    mut state: ResMut<WorkshopState>,
) {
    let host = host.map(|h| *h).unwrap_or_default();
    // Not while the workshop is open (its repairs reach the ride when it
    // closes).
    if !keeps_damage(host.capture, host.no_hearts) || state.scene.is_some() {
        return;
    }
    let Some(d) = ride.damage.as_ref() else {
        return;
    };
    let name = riders.map_or_else(
        || ocw_client::riders::Rider::default().name,
        |r| r.riding.name.clone(),
    );
    let now = state.wallet.clock();
    let start = ride.session_start;
    let Some(active) = state.wallet.get(&name).map(|g| g.active.clone()) else {
        return;
    };
    if state.damage_session != start {
        state.damage_session = start;
        state.ride_bike = Some(active.clone());
        state.last_damage = None;
    }
    // Only a change of the server's damage is kept.
    let sig: Vec<u32> = std::iter::once(ocw_sim::damage::per_mille(d.rider))
        .chain(d.parts.iter().map(|c| ocw_sim::damage::per_mille(*c)))
        .chain([u32::from(d.spare)])
        .collect();
    if state.last_damage.as_ref() == Some(&sig) {
        return;
    }
    state.last_damage = Some(sig);
    let bike = state.ride_bike.clone().unwrap_or(active);
    let Some(g) = state.wallet.get(&name) else {
        return;
    };
    let Some(b) = g.bike(&bike) else {
        return;
    };
    let before = g.carried(b);
    let Some(kept) = ocw_client::damage::Carried::keep(d, before.as_ref(), false, now) else {
        return;
    };
    if state.wallet.keep_damage(&name, &bike, &kept) {
        state.dirty = true;
        // Signed in: the account keeps it (4O part 4), sent by
        // `follow_account` while the backend answers.
        if state.wallet.is_account()
            && let Some(g) = state.wallet.get(&name)
            && let Some(b) = g.bike(&bike)
        {
            let report = Action::Damage {
                bike: bike.clone(),
                condition: b.condition.clone(),
                injury: g.injury.map(|i| ocw_account_api::workshop::Injury {
                    condition_pm: i.condition_pm,
                    at_unix: i.at_unix,
                }),
            };
            state.damage_report = Some(report);
        }
    }
}

/// The workshop needs an account here and nobody is signed in: everything
/// can be looked at, nothing changed.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
struct SignedOut(bool);

fn note_signed_out(world: &mut World) {
    let shown = world.get_resource::<ShownAccess>().map(|s| s.0);
    let mut s = world.resource_mut::<WorkshopState>();
    if s.shown_access != shown {
        s.shown_access = shown;
    }
    let now = SignedOut(locked(world).is_err());
    if world.get_resource::<SignedOut>() != Some(&now) {
        world.insert_resource(now);
    }
}

/// What the pages show as the rider's access whatever it is (the hidden
/// option `--workshop-as` of the desktop app, for pictures).
#[derive(Resource, Debug, Clone, Copy)]
pub struct ShownAccess(pub order::Access);

/// Whether the rider may change things.
fn access_now(s: &WorkshopState, signed_out: bool) -> order::Access {
    if let Some(a) = s.shown_access {
        return a;
    }
    match &s.wallet.account {
        _ if signed_out => order::Access::SignedOut,
        Some(a) if !a.online => order::Access::Offline,
        None if s.connecting => order::Access::Offline,
        _ => order::Access::Open,
    }
}

/// The stand bike's hotspot anchors (world) and every bike's box.
fn geometry(
    w: &Workshop,
    g: &Garage,
    models: &BikeModels,
    layout: &ocw_assets::workshop::Layout,
    looks: &[(Vec<String>, Option<Rgb>)],
) -> (Vec<(Slot, Vec3)>, Vec<[Vec3; 8]>) {
    let mut anchors = Vec::new();
    let mut boxes = Vec::new();
    let swap = w.swap.map(|s| (s.from, s.to, s.progress()));
    for (i, id) in w.bikes.iter().enumerate() {
        let Some(b) = g.bike(id) else { continue };
        let built = models.get(b.profile(), &looks[i].0);
        let pose = bike_pose(layout, i, w.stand, swap, &built);
        boxes.push(bike_corners(pose, &built));
        if i == w.stand {
            for (slot, p) in &built.anchors {
                if let Some(s) = Slot::parse(slot) {
                    anchors.push((s, pose.0 + pose.1 * *p));
                }
            }
        }
    }
    (anchors, boxes)
}

/// The parts' models of every bike (the stand bike with the preview).
fn looks(
    w: &Workshop,
    g: &Garage,
    ctx_stand: Option<(Vec<String>, Option<Rgb>)>,
) -> Vec<(Vec<String>, Option<Rgb>)> {
    w.bikes
        .iter()
        .enumerate()
        .map(|(i, id)| {
            if i == w.stand
                && let Some(l) = &ctx_stand
            {
                return l.clone();
            }
            let Some(b) = g.bike(id) else {
                return (Vec::new(), None);
            };
            let models = Slot::ALL
                .into_iter()
                .filter_map(|s| g.part_on(cat(), b, s).map(|p| p.model.clone()))
                .collect();
            (models, b.paint())
        })
        .collect()
}

/// The scene's pointer gestures that a press on the open panel takes for
/// itself: the drag's turn, the wheel's zoom, the tap, the hover and the
/// double tap.
pub fn panel_owns(a: &Act) -> bool {
    matches!(
        a,
        Act::Orbit(..) | Act::Zoom(_) | Act::Activate(_) | Act::Point(_) | Act::ResetView
    )
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system: one parameter per resource
fn workshop_input(
    time: Res<Time>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    motion: Option<Res<AccumulatedMouseMotion>>,
    scroll: Option<Res<AccumulatedMouseScroll>>,
    mut touches: MessageReader<TouchInput>,
    pads: Query<&Gamepad>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (context, feel, down): (
        Res<InputContext>,
        Option<Res<ocw_render::camera::CameraFeel>>,
        Option<Res<bevy::input::touch::Touches>>,
    ),
    mut pointer: ResMut<WorkshopPointer>,
    models: Res<BikeModels>,
    riders: Option<Res<RiderProfiles>>,
    mut console: ResMut<ConsoleState>,
    mut state: ResMut<WorkshopState>,
    mut ride_now: ResMut<RideNow>,
    (host, mut navigation, signed_out, mut panel, menu): (
        Option<Res<WorkshopHost>>,
        ResMut<PageNavigation>,
        Option<Res<SignedOut>>,
        Option<ResMut<ocw_render::workshop_page::PagePointer>>,
        Option<Res<ocw_render::menu::MenuView>>,
    ),
) {
    let ride_url = host.as_ref().and_then(|h| h.ride_url);
    let signed_out = signed_out.is_some_and(|s| s.0);
    let dt = time.delta_secs();
    let now = time.elapsed_secs_f64();
    let touch_events: Vec<TouchInput> = touches.read().cloned().collect();
    let pointer_events = std::mem::take(&mut pointer.0);
    if state.scene.is_none() {
        return;
    }
    let st = &mut *state;
    let mut acts = std::mem::take(&mut st.queued);
    if let Some(t) = touch_events.last() {
        st.pointer_at = Some(t.position);
    } else if let Some(at) = windows.single().ok().and_then(Window::cursor_position)
        && now - st.last_touch_s > 0.5
    {
        st.pointer_at = Some(at);
    }
    // The menu's page over the workshop closed: a second tap on its *Back*
    // is none on the row under it.
    let under_menu = *context == InputContext::Menu;
    if std::mem::replace(&mut st.under_menu, under_menu) && !under_menu {
        st.replaced = st.pointer_at.map(|at| (now, at));
    }
    if let Some(scene) = &mut st.scene {
        scene.menu_below = under_menu && menu.is_some_and(|m| m.side);
    }
    let twice = st.replaced.is_some_and(|(t, at)| {
        now - t < DOUBLE_PRESS_S
            && st
                .pointer_at
                .is_some_and(|p| p.distance(at) < DOUBLE_PRESS_PX)
    });
    let mut dt = dt;
    if let Some(scene) = st.scene.as_mut().filter(|s| s.cam.on_start_flight()) {
        // The flight at the app's start (spec 3.2.8): any key, button, click
        // or tap ends it, and does nothing else: at the wall nothing of the
        // room has the input ([`Workshop::act`]). A long frame slows it down
        // instead of making it jump.
        let skipped = keys
            .as_ref()
            .is_some_and(|k| k.get_just_pressed().next().is_some())
            || buttons
                .as_ref()
                .is_some_and(|b| b.get_just_pressed().next().is_some())
            || pads.iter().any(|p| p.get_just_pressed().next().is_some())
            || touch_events.iter().any(|t| t.phase == TouchPhase::Started);
        if skipped {
            scene.cam.finish();
        }
        dt = if st.hold_flight { 0.0 } else { dt.min(0.05) };
    }
    // The device that worked the start room's list has the workshop's marker
    // too.
    if st.room && *context == InputContext::Menu {
        if !touch_events.is_empty() {
            st.last_touch_s = now;
            st.active = ActiveInput::Touch;
        } else if pads.iter().any(|p| Pad::of(p).active()) {
            st.active = ActiveInput::Gamepad;
        } else if keys
            .as_ref()
            .is_some_and(|k| k.get_just_pressed().next().is_some())
        {
            st.active = ActiveInput::Keyboard;
        } else if now - st.last_touch_s > 0.5
            && (buttons
                .as_ref()
                .is_some_and(|b| b.get_just_pressed().next().is_some())
                || motion
                    .as_ref()
                    .is_some_and(|m| m.delta.length() > input::MOUSE_NUDGE_PX))
        {
            st.active = ActiveInput::Mouse;
        }
    }
    // Devices only in the workshop's context (not under the console).
    if *context == InputContext::Workshop {
        if let Some(k) = &keys {
            let a = input::keyboard(k, dt);
            if !a.is_empty() {
                st.active = ActiveInput::Keyboard;
            }
            acts.extend(a);
        }
        let mut latch = st.latch;
        for pad in &pads {
            let p = Pad::of(pad);
            if p.active() {
                st.active = ActiveInput::Gamepad;
            }
            // The shared stick feel (spec 3.2.6 C5): dead zone, curve,
            // sensitivity, invert Y.
            let f = feel.as_deref().map(|f| f.settings.feel).unwrap_or_default();
            acts.extend(input::gamepad(&p, &mut latch, dt, &f));
        }
        st.latch = latch;
        // ← / → held on a value run through it (the race number: from ten to
        // ten).
        let on_value = st
            .scene
            .as_ref()
            .and_then(|s| s.page.as_ref())
            .is_some_and(pages::Open::on_value);
        let dir = if on_value {
            input::held_dir(keys.as_deref(), pads.iter())
        } else {
            0
        };
        acts.extend(st.hold.update(dir, dt));
        for t in &touch_events {
            st.last_touch_s = now;
            st.active = ActiveInput::Touch;
            let e = match t.phase {
                TouchPhase::Started => Touch::Down {
                    id: t.id,
                    at: t.position,
                    t: now,
                },
                TouchPhase::Moved => Touch::Move {
                    id: t.id,
                    at: t.position,
                    t: now,
                },
                TouchPhase::Ended | TouchPhase::Canceled => Touch::Up {
                    id: t.id,
                    at: t.position,
                    t: now,
                },
            };
            acts.extend(st.gestures.event(e));
        }
        // The fingers the window still has down (a lift the scene missed
        // leaves no phantom finger).
        if let Some(d) = &down {
            st.gestures.forget_lifted(|id| d.get_pressed(id).is_some());
        }
        st.gestures.tick(now);
        // The mouse, unless a touch just happened (Windows' emulated mouse).
        if let (Some(b), Ok(w)) = (&buttons, windows.single())
            && now - st.last_touch_s > 0.5
        {
            let wheel = scroll.as_ref().map_or(0.0, |s| match s.unit {
                MouseScrollUnit::Line => s.delta.y,
                MouseScrollUnit::Pixel => s.delta.y / 40.0,
            });
            let moved = motion.as_ref().map_or(Vec2::ZERO, |m| m.delta);
            let m = input::Mouse {
                at: w.cursor_position(),
                moved,
                wheel,
            };
            let a = st.mouse.update(b, m, dt);
            if moved.length() > input::MOUSE_NUDGE_PX || b.get_just_pressed().next().is_some() {
                st.active = ActiveInput::Mouse;
            }
            acts.extend(a);
        }
        // What is on the open panel is the panel's: it neither turns the
        // bike nor zooms nor taps the scene behind it.
        if panel.as_deref().is_some_and(|p| p.owns_input()) {
            acts.retain(|a| !panel_owns(a));
        }
        // A click or a tap on the scene's own buttons is theirs, not the
        // body's behind them (v7.96).
        if pointer_events
            .iter()
            .any(|e| !matches!(e, WorkshopPointerEvent::PageHover(_)))
        {
            // (Two quick taps on a key are two presses, no double tap.)
            acts.retain(|a| !matches!(a, Act::Activate(_) | Act::ResetView));
        }
        if twice {
            acts.retain(|a| !matches!(a, Act::Activate(_)));
        }
        // A button has priority even on the frame the mouse preview
        // would open, and even if the marker has reached a row end.
        let navigating = acts.iter().any(|a| {
            matches!(
                a,
                Act::Left
                    | Act::Right
                    | Act::Up
                    | Act::Down
                    | Act::Confirm
                    | Act::Back
                    | Act::SlotPrev
                    | Act::SlotNext
                    | Act::Action
            )
        });
        if navigating {
            st.leave_at = None;
            if let Some(p) = panel.as_deref_mut() {
                p.take_focus();
            }
        }
        for e in pointer_events {
            // The pointer left a picture: what is on comes back a moment
            // later, unless it is over another one by then (spec 4R).
            if navigating && matches!(e, WorkshopPointerEvent::PageHover(_)) {
                continue;
            }
            st.leave_at =
                (e == WorkshopPointerEvent::PageHover(None)).then_some(now + LEAVE_DELAY_S);
            if twice && !matches!(e, WorkshopPointerEvent::PageHover(_)) {
                continue;
            }
            acts.push(match e {
                WorkshopPointerEvent::Page(t) => {
                    let pays = |t| matches!(t, Target::Yes | Target::Repair { .. });
                    if (t == Target::Undo || pays(t))
                        && st.box_at.is_some_and(|b| now - b < DOUBLE_PRESS_S)
                    {
                        continue;
                    }
                    if matches!(t, Target::Buy | Target::Sell) || pays(t) {
                        st.box_at = Some(now);
                    }
                    Act::Press(t)
                }
                WorkshopPointerEvent::PageHover(None) => continue,
                WorkshopPointerEvent::PageHover(t) => Act::Hover(t),
                WorkshopPointerEvent::Back => Act::BackButton,
                // The garage door's "Go Ride! 🚴🏻".
                WorkshopPointerEvent::GoRide => Act::GoRide,
            });
        }
        // The gap between cards can use up part of the grace period.
        // Wait for the next preview instead of briefly switching back.
        if st.leave_at.is_some_and(|t| now >= t)
            && !panel.as_deref().is_some_and(|p| p.preview_pending())
        {
            st.leave_at = None;
            acts.push(Act::Hover(None));
        }
    }
    let name = riders.as_ref().map_or_else(
        || ocw_client::riders::Rider::default().name,
        |r| r.riding.name.clone(),
    );
    // A rider made or taken in Settings → Riders with the workshop open has
    // no garage yet: without an account nothing brings one, and the scene
    // took no input any more (bug 2026-12-24, 4C *Race number*). Signed in
    // the account's is on its way (`connecting`): no local one for it.
    if st.wallet.get(&name).is_none() && !st.wallet.is_account() && !st.connecting {
        let bike = riders.as_ref().map_or_else(
            || ocw_client::riders::Rider::default().bike(),
            |r| r.riding.bike(),
        );
        st.wallet.garage(&name, bike);
    }
    let Some(g) = st.wallet.get(&name).cloned() else {
        // The rider's garage is not there yet (the account's rider still
        // on its way, the browser's `?open=mirror` after a reload): the
        // scripted steps wait for it instead of being lost.
        acts.truncate(64);
        st.queued = acts;
        return;
    };
    let balance = st.wallet.balance(&name);
    let (access, undo) = (access_now(st, signed_out), !st.wallet.is_account());
    let offer = st.offer.clone();
    let waiting = !st.paying.is_empty();
    let wallet = (!st.wallet.training).then(|| whose_hearts(st));
    let size = windows.single().map_or(Vec2::new(1280.0, 720.0), |w| {
        Vec2::new(w.width(), w.height())
    });
    let character = riders
        .as_ref()
        .map(|r| r.riding.character())
        .unwrap_or_default();
    let rider_look = riders.as_ref().map(|r| r.riding.look()).unwrap_or_default();
    let page_back = st.page_back;
    let room = st.room;
    let scene = st.scene.as_mut().expect("open");
    scene.page_back = page_back;
    scene.room = room;
    let layout = ocw_assets::workshop::layout(scene.bikes.len());
    let rest = layout.rider_hotspots(character.scale()).to_vec();
    let looks0 = looks(scene, &g, None);
    let (anchors, boxes) = geometry(scene, &g, &models, &layout, &looks0);
    let ctx = Ctx {
        cat: cat(),
        garage: &g,
        balance,
        layout: &layout,
        size,
        anchors: &anchors,
        boxes: &boxes,
        character,
        look: rider_look,
        weight_kg: riders.as_ref().map_or(75.0, |r| r.riding.weight_kg),
        rider_spots: &rest,
        access,
        undo,
        offer: offer.as_ref().and_then(Offer::done),
        refused: offer.as_ref().and_then(Offer::refusal),
        waiting,
        wallet,
    };
    // The rider's parts where its bones are (the taps hit them there).
    let spots = body_spots(scene, &ctx, time.elapsed_secs());
    let ctx = Ctx {
        rider_spots: &spots,
        ..ctx
    };
    if let Some(at) = acts.iter().find_map(|a| match a {
        Act::Activate(at) => Some(*at),
        _ => None,
    }) {
        LAST_TAP.with(|t| t.set(Some((at, size))));
    }
    if acts.is_empty()
        && !scene.cam.moving()
        && let Some(name) = st.wanted.pop_front()
    {
        match scene.target_named(&ctx, &name) {
            Some(t) => acts.push(Act::Press(t)),
            None => warn!("workshop.page: nothing named {name:?} to press"),
        }
    }
    let row = |w: &Workshop| w.page.as_ref().and_then(|o| o.row);
    let tried = |w: &Workshop| w.page.as_ref().and_then(|o| o.tried.clone());
    let before = (row(scene), tried(scene));
    let shows = |w: &Workshop| {
        let page = w.page.as_ref().filter(|_| w.panel_shows());
        page.map(|o| (o.tab, o.row))
    };
    let shown = shows(scene);
    let mut out = scene.update(&acts, &ctx);
    out.extend(scene.tick(dt));
    st.last_tab = scene.tab;
    if shows(scene) != shown
        && let Some(at) = st.pointer_at
        && acts
            .iter()
            .any(|a| matches!(a, Act::Press(_) | Act::Activate(_) | Act::BackButton))
    {
        st.replaced = Some((now, at));
    }
    let after = (row(scene), tried(scene));
    // Undo is offered until the page is left; a refusal goes with what it
    // is about; what the list says, with the next press.
    let pressed = |a: &Act| {
        !matches!(
            a,
            Act::Hover(_) | Act::Orbit(..) | Act::Zoom(_) | Act::Point(_)
        )
    };
    if after.0 != before.0
        || (after.1 != before.1 && offer.as_ref().is_some_and(|o| o.refused))
        || (before.0.is_none() && acts.iter().any(pressed))
    {
        st.offer = None;
    }
    for o in out {
        match o {
            Out::Line(l) => console.queue(l),
            Out::ToList => st.to_list = true,
            // The workshop app has no ride of its own (4Q): "Go Ride!" on
            // the door asks the page to open the ride app, the scene
            // stays until the page is gone.
            Out::Leave { then, .. }
                if then.as_deref() == Some(model::GO_RIDE_THEN) && ride_url.is_some() =>
            {
                navigation.0 = ride_url.map(str::to_owned);
                info!("go ride: the page opens {ride_url:?}");
                break;
            }
            Out::Leave { apply, then } => {
                st.scene = None;
                ride_now.release_steering = true;
                if apply {
                    console.queue("workshop.apply");
                }
                console.queue(then.unwrap_or_else(|| "menu open".into()));
                info!("workshop closed");
                break;
            }
        }
    }
}

thread_local! {
    /// The last click or tap the scene got and the window's size then
    /// (logical px; the browser tests read it through the view).
    static LAST_TAP: std::cell::Cell<Option<(Vec2, Vec2)>> = const { std::cell::Cell::new(None) };
}

/// The open panel for the browser tests: its tab, list and page, the box,
/// what every target on it is called, and where the marker is.
pub fn page_json(v: &WorkshopView) -> Option<serde_json::Value> {
    let p = v.page.as_ref()?;
    Some(serde_json::json!({
        "tab": p.tabs.0.get(p.tabs.1),
        "list": p.list.iter().map(|r| [&r.name, &r.now]).collect::<Vec<_>>(),
        "above": p.above,
        "title": p.title,
        "hearts": p.hearts,
        "targets": p.targets().into_iter().collect::<std::collections::BTreeMap<_, _>>(),
        "mark": v.page_focus.map(|(t, _)| t.name()),
        "preview": v.page_preview,
        "box": p.buy.as_ref().map(|b| serde_json::json!({
            "name": b.name,
            "place": b.place,
            "compare": b.compare,
            "note": b.note,
            "buttons": b.buttons.iter().map(|b| &b.label).collect::<Vec<_>>(),
        })),
    }))
}

/// The last click or tap the scene got, with the window's size (tests).
pub fn last_tap() -> Option<(Vec2, Vec2)> {
    LAST_TAP.with(|t| t.get())
}

thread_local! {
    /// The room's stations seen now and where (window logical px; the
    /// browser tests tap them, also from the dressing room).
    static ROOM_ITEMS: std::cell::RefCell<Vec<(String, Vec2)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The room's stations on the window now (name, centre; tests).
pub fn room_items() -> Vec<(String, Vec2)> {
    ROOM_ITEMS.with(|r| r.borrow().clone())
}

/// The world points of the rider's parts now: on the shown rider's bones –
/// turned with it, moving with its idle animation at time `t` (s) –, else
/// the layout's rest points.
pub fn body_spots(scene: &Workshop, ctx: &Ctx, t: f32) -> Vec<Vec3> {
    if !scene.dressing() || scene.trying_on() {
        return ctx.rider_spots.to_vec();
    }
    let (l, _) = scene.rider_look(ctx);
    ocw_render::workshop::standing_rider_spots(ctx.layout, &l.character, scene.rider_yaw(), t)
        .to_vec()
}

/// The scene → [`WorkshopView`].
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn write_view(
    time: Res<Time>,
    state: Res<WorkshopState>,
    models: Res<BikeModels>,
    riders: Option<Res<RiderProfiles>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut view: ResMut<WorkshopView>,
    decor: Option<Res<decor::WorkshopDecor>>,
    wall: Option<Res<crate::open_rooms::Wall>>,
    signed_out: Option<Res<SignedOut>>,
) {
    let Some(scene) = &state.scene else {
        if view.open {
            *view = WorkshopView::default();
        }
        return;
    };
    let rider = riders
        .as_ref()
        .map(|r| r.riding.clone())
        .unwrap_or_default();
    let Some(g) = state.wallet.get(&rider.name) else {
        return;
    };
    let balance = state.wallet.balance(&rider.name);
    let access = access_now(&state, signed_out.is_some_and(|s| s.0));
    let undo = !state.wallet.is_account();
    let offer = state.offer.as_ref();
    let layout = ocw_assets::workshop::layout(scene.bikes.len());
    let size = windows.single().map_or(Vec2::new(1280.0, 720.0), |w| {
        Vec2::new(w.width(), w.height())
    });
    let character = rider.character();
    let rider_look = rider.look();
    let rest = layout.rider_hotspots(character.scale()).to_vec();
    // The stand bike's look with the live preview.
    let looks0 = looks(scene, g, None);
    let (anchors, boxes) = geometry(scene, g, &models, &layout, &looks0);
    let ctx = Ctx {
        cat: cat(),
        garage: g,
        balance,
        layout: &layout,
        size,
        anchors: &anchors,
        boxes: &boxes,
        character,
        look: rider_look,
        weight_kg: rider.weight_kg,
        rider_spots: &rest,
        access,
        undo,
        offer: offer.and_then(Offer::done),
        refused: offer.and_then(Offer::refusal),
        waiting: !state.paying.is_empty(),
        // (Training mode knows no hearts.)
        wallet: (!state.wallet.training).then(|| whose_hearts(&state)),
    };
    // The rider's parts on its bones this frame (the turn, the idle
    // animation; the same time and pose `ocw_render`'s rider takes).
    let spots = body_spots(scene, &ctx, time.elapsed_secs());
    let ctx = Ctx {
        rider_spots: &spots,
        ..ctx
    };
    let stand_look = scene.stand_look(&ctx);
    let new_on_stand = scene.new_on_stand(&ctx).map(|n| n.0);
    let all = looks(scene, g, Some(stand_look));
    let pose = scene.pose(&layout);
    let bikes = scene
        .bikes
        .iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let b = g.bike(id)?;
            Some(BikeView {
                profile: (new_on_stand.filter(|_| i == scene.stand)).unwrap_or(b.profile()),
                // The "newk it" livery is a paint (spec 14 Phase 4, 4B).
                variants: ocw_assets::livery::with_paint(
                    all[i].0.clone(),
                    Some(all[i].1.unwrap_or(rider_look.frame)),
                ),
                paint: all[i].1,
                card: vec![
                    g.label(cat(), b),
                    format!("{} · {}", b.profile().bike().name(), b.profile().id()),
                    format!("{:.2} kg", bike_kg(g, b)),
                    format!("parts {}", hearts(i64::from(bike_value(g, b)))),
                    // The build physics (4G): what the parts do.
                    {
                        let built = picker::build_with(cat(), g, b, None);
                        built
                            .effect_from(&ocw_sim::Build::stock(built.profile))
                            .line()
                    },
                ],
            })
        })
        .collect();
    // What of the bike or the rider a press opens.
    let parts: Vec<PartView> = if !scene.panel_shows() || scene.cam.moving() {
        Vec::new()
    } else if scene.dressing() {
        picker::Region::ALL
            .iter()
            .zip(&spots)
            .zip(scene.rider_points(&ctx))
            .map(|((r, pos), screen)| PartView {
                label: r.name().to_string(),
                pos: *pos,
                screen,
            })
            .collect()
    } else {
        anchors
            .iter()
            .zip(scene.part_points(&ctx))
            .map(|((slot, pos), screen)| PartView {
                label: slot.name().to_string(),
                pos: *pos,
                screen,
            })
            .collect()
    };
    // The open panel (4T).
    let (page, page_preview) = scene
        .panel_with_preview(&ctx, Some(state.active))
        .map(|(mut p, label)| {
            p.hearts = if state.wallet.training {
                String::new()
            } else {
                hearts(balance)
            };
            if p.tabs.1 == 2 {
                p.above
                    .extend(injury_card(g.rider_condition(state.wallet.clock())));
            }
            (Some(p), label)
        })
        .unwrap_or_default();
    let page_focus = scene
        .page
        .as_ref()
        .map(|o| (o.mark, state.active != ActiveInput::Touch));
    // The rider in the changing corner (W4), or on the stand bike; with what
    // is tried on.
    let rider_show = scene.dressing().then(|| {
        let (look, kit) = scene.rider_look(&ctx);
        RiderShow {
            look,
            kit,
            name: rider.name.clone(),
            on_stand: scene.trying_on(),
            yaw: scene.rider_yaw(),
            // The self-tinting lens shows both its ends on its page.
            lens_cycle: scene.page.as_ref().is_some_and(|o| {
                o.row == Some(order::RowId::Glasses)
                    && (matches!(o.shown(), Some(order::What::Part(id))
                        if cat().get(id).is_some_and(|p| p.slot == Slot::Lens))
                        || (o.shown().is_none() && g.kit.contains_key(Slot::Lens.id())))
            }),
        }
    });
    let home = scene.view().at_wall();
    let keys_or_pad = state.active != ActiveInput::Touch;
    // (The door with the focus: no room item has it.)
    let room_sel = scene.room_sel.filter(|_| !scene.go_ride_focus);
    let items: Vec<(String, Vec2)> = scene
        .room_items(&ctx)
        .into_iter()
        .filter_map(|(it, at)| Some((it.name(scene.stand).to_string(), at?)))
        .collect();
    ROOM_ITEMS.with(|r| *r.borrow_mut() = items);
    let new = WorkshopView {
        open: true,
        under_menu: state.under_menu,
        eye: pose.eye,
        target: pose.target,
        fov_y: pose.fov,
        bikes,
        stand: scene.stand,
        swap: scene.swap.map(|s| (s.from, s.to, s.progress())),
        // The room's focus: shown for the keys, the pad and the mouse,
        // never for touch (the user, 2026-12-01).
        focus: match room_sel {
            Some(model::RoomItem::Bike(i)) if keys_or_pad => Some(i),
            _ => None,
        },
        plus_focused: keys_or_pad && room_sel == Some(model::RoomItem::Plus),
        station_focus: if scene.view() == camera::View::PhotoWall {
            // The photo wall: the photo with the focus (keys, pad, mouse).
            scene
                .photos
                .get(scene.photo_sel)
                .filter(|_| keys_or_pad)
                .map(|p| (*p, "Photo".to_string()))
        } else {
            room_sel.filter(|_| keys_or_pad).and_then(|it| {
                scene
                    .room_mark(&ctx, it)
                    .map(|p| (p, it.name(scene.stand).to_string()))
            })
        },
        moving: scene.cam.moving(),
        parts,
        page_focus,
        page_preview,
        // No ride HUD in the workshop (the user, 2026-12-01; v7.96): only
        // the hearts at the top.
        status: String::new(),
        hearts: if page.is_some() || (state.room && state.wallet.training) {
            // Everything is free there (spec 3.2.4 Q4): nothing to count.
            String::new()
        } else {
            hearts(balance)
        },
        caption: scene.caption.clone().filter(|_| page.is_none()),
        // Opened from the account page there is no ride behind the scene:
        // no ride window (its camera drew the test route for nothing; a
        // phone's memory, spec 4C *The phone's memory budget*).
        // Nor on an upright phone, where it would be a few millimetres.
        ride_window: state.ride_window && !state.page_back && size.x > size.y,
        // From the room, the photos and the bike to the panel.
        back: !home && page.is_none(),
        wall_lights: state.room,
        board: (wall.as_ref().filter(|_| state.room)).map(|w| w.board.clone()),
        calendar: (wall.as_ref().filter(|_| state.room)).map(|w| w.calendar.clone()),
        // The garage door's "Go Ride! 🚴🏻" (the user, 2026-12-05).
        go_ride: scene
            .go_ride_spot(&ctx)
            .map(|_| scene.go_ride_focus && keys_or_pad),
        go_ride_at: scene.go_ride_spot(&ctx),
        frame: rider.look().frame,
        helmet_on_hook: rider_show
            .as_ref()
            .filter(|_| scene.helmet_off())
            .map(|r| r.kit.clone()),
        rider: rider_show,
        mirror: state.mirror,
        decor: decor.as_ref().and_then(|d| d.view.clone()),
        page,
    };
    view.set_if_neq(new);
}

/// The rider's injury over the Rider's list (W6, Phase 12 Q6): the level and the
/// time to heal (real time; easy riding heals 1 % a minute).
pub fn injury_card(rider: f64) -> Vec<String> {
    if rider >= 1.0 {
        return Vec::new();
    }
    let level = ocw_sim::damage::Injury::of(rider);
    vec![
        format!(
            "Rider: {} {} ({:.0} %)",
            level.status().icon(),
            level.label(),
            rider * 100.0
        ),
        format!(
            "Heals in {} – or 1 % a minute of easy riding",
            ocw_sim::damage::heal_text(ocw_sim::damage::hours_to_heal(rider))
        ),
    ]
}

/// `workshop.apply`: run by the scene when it closes with a change.
pub fn register_apply(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("workshop.apply")
            .about("Ride the bike on the stand now (the workshop runs it when it closes)"),
        |world, _| {
            apply_bike(world);
            Ok(String::new())
        },
    ));
}
