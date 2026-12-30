//! The in-game menu as a Bevy-free model (spec §3.2.1): pages, the page
//! stack, the focused item. Input arrives as abstract [`Action`]s; what the
//! app has to do comes back as an [`Effect`]. Menu functions are console
//! command lines, so menu, console and scripts share one code path.
//!
//! The Settings sub pages, the Workshop (M2) and the lists of the Ride and
//! Navi pages (M3) are [`Page::Sub`]: their rows come from
//! `settings::pages` / `ride::pages` (current values, left / right change
//! them), passed in with [`Menu::apply_with`]. Longer lists are paged
//! ([`PAGE_ROWS`] rows, then Previous / Next), so no page has more than
//! [`MAX_ITEMS`] items (ten-foot rule); in touch mode a window with room
//! for fewer finger-sized items pages its lists earlier
//! ([`Menu::set_room`], spec 3.2.2 *Touch mode*). Rows that would end the ride
//! (another ride) ask first ([`Page::ConfirmSwitch`]), as do event starts
//! ([`Page::ConfirmEvent`]); Cancel is focused on both.
//!
//! Shared by the desktop and browser apps (spec §14 Phase 10, B6: one
//! menu). [`Platform`] hides what an app does not have: the browser has
//! no Quit, Restart, files or Strava, its anonymous riders a locked
//! workshop (Q5), and its own Captures page (downloads).

use super::calendar;
use super::pages::{self as sub, Activate, Row};
use super::room::{RoomList, RoomRow, TrainerNow};

/// At most this many items on a page (ten-foot UI, spec §3.2.1).
pub const MAX_ITEMS: usize = 7;
/// Rows per page of a paged list (+ Previous, Next and Back).
pub const PAGE_ROWS: usize = 4;

/// Abstract menu input (keyboard, mouse and gamepad map onto these).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Open the menu at its top page (Esc / Start while it is closed).
    Open,
    /// Close the menu from any page (Start while it is open).
    Close,
    Up,
    Down,
    /// Change the focused row's value (value rows of [`Page::Sub`]); on a
    /// row without a value of a paged list: the previous / next page.
    Left,
    Right,
    /// The previous / next tab of the Settings and Workshop pages (Q / E,
    /// PgUp / PgDn, LB / RB).
    TabPrev,
    TabNext,
    Confirm,
    /// One page up; closes the menu at the top page.
    Back,
    /// The mouse moved onto item `i`.
    Hover(usize),
    /// Item `i` was clicked.
    Click(usize),
    /// The ‹ (−1) or › (+1) arrow of value row `i` was clicked or tapped
    /// (mouse and touch reach every value, spec §3.2.2).
    Step(usize, i8),
    /// Shift + ← (−1) / → (+1): a fine step (the calendar's time stepper:
    /// one minute, spec §14 Phase 9 S9a); elsewhere Left / Right.
    Fine(i8),
    /// Open the menu at the riders (`menu workshop-page`: the page that
    /// chose the rider until the workshop's own pages, spec 14 Phase 4, 4T).
    RiderPage,
    /// Open the menu at the trust dialog ([`Page::ConfirmTrust`], spec
    /// §4.7 *User keys*): a world signed by a key nobody here trusts was
    /// chosen, or the host of a shared ride switched to one.
    TrustDialog,
    /// Open the menu at OCW Studio's patch question ([`Page::ConfirmPatch`],
    /// spec 14 Phase 16, 16H Q16 (b)): the package just opened has a world
    /// patch next to it.
    PatchDialog,
    /// Open the menu at this page (over the top page): an app's question
    /// (Strava's waiting recordings, spec §2.8.1) or a test run's view.
    OpenSub(sub::Page),
    /// Open this page over the workshop: it stands alone, and Back or Close
    /// leads to the workshop again, in the start room too.
    OverWorkshop(sub::Page),
    /// Show this page alone, without the top page under it: the app's own
    /// pages of the start room and the end card (spec 3.2.8,
    /// [`Page::alone`]).
    Show(Page),
    /// Close the menu if it shows this page (the load is over).
    Hide(Page),
    /// Ask before a hosted ride with other riders ends (`ride.end` on the
    /// console; spec 3.2.8).
    AskEndHosted(EndTo),
    /// *Join* on the line of a subscribed ride (its card's key; spec 3.2.8
    /// stage 9): joins from the start room, asks first in a ride
    /// ([`Page::JoinOpened`]).
    JoinPlanned(u32),
}

/// Where *End ride* leads (spec 3.2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndTo {
    /// Back to the start room.
    Room,
    /// Out of the app.
    Quit,
}

impl EndTo {
    /// The line that does it, the question being answered.
    pub fn line(self) -> &'static str {
        match self {
            Self::Room => super::room::TO_ROOM,
            Self::Quit => super::room::QUIT,
        }
    }
}

/// What the app does after an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    /// The menu opened: hold the steering in autodrive.
    Opened,
    /// The menu closed: restore the steering.
    Closed,
    /// Run this console command line (e.g. `reset`, `quit`).
    Command(String),
}

/// The menu's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Top,
    Ride,
    /// Ride → Events: the local events (spec §2.3.1).
    Events,
    /// Ride → Host a ride in the browser: why it needs the desktop app.
    HostBrowser,
    Navi,
    Settings,
    /// A Settings sub page, the Workshop or a list of the Ride / Navi
    /// pages, with rows from `settings::pages` / `ride::pages`.
    Sub(sub::Page),
    ConfirmRestart,
    ConfirmQuit,
    /// *End ride* (spec 3.2.8): back to the start room, or quit the app.
    EndRide,
    /// "End the shared ride?": a hosted ride others have joined, before it
    /// ends ([`Menu::pending`]); Cancel is focused.
    ConfirmEndHosted,
    /// "Leave this ride?": the line of a subscribed ride whose room is open was
    /// pressed in a ride ([`Menu::pending`]): what becomes of it, from the
    /// app. *Ride on* is focused.
    JoinOpened,
    /// The end card at a route's end: the ride's numbers (from the app),
    /// *Back to the room*, *Ride again*, *Ride on*.
    RideEnded,
    /// The loading strip in the start room: what loads and how far, with
    /// *Cancel*.
    LoadingRide,
    /// A ride that did not start: why (from the app), in the room.
    NotStarted,
    /// The start room's list (spec 3.2.8): what lies under every page
    /// there, as [`Page::Top`] does in a ride. Back opens
    /// [`Page::RoomMore`].
    Room,
    /// *More*: my rides, the settings, the account, quit.
    RoomMore,
    /// Before the first ride without a trainer: connect one, or ride with
    /// the test rider ([`Menu::pending`] waits).
    NoTrainer,
    /// The ride waits under its cover for the trainer that is connecting.
    WaitTrainer,
    /// "Change the ride?" before a `ride.switch` line ([`Menu::pending`]).
    ConfirmSwitch,
    /// "Start the event?" before an `event …` line ([`Menu::pending`]).
    ConfirmEvent,
    /// The browser's downloads: screenshot, video, the ride's FIT file.
    Captures,
    /// The workshop of an anonymous browser rider (Q5): locked.
    WorkshopLocked,
    /// The trust dialog (spec §4.7 *User keys*): the world, the claimed
    /// signer, the key's fingerprint; Trust this key, Load once, Cancel
    /// (focused). The text comes from the app's pending request.
    ConfirmTrust,
    /// "Remove this key?" before a `world trust remove …` line
    /// ([`Menu::pending`]); Cancel is focused.
    ConfirmForget,
    /// "Delete this ride?" before a `history.delete N` line ([`Menu::pending`];
    /// spec 14 Phase 7, 7A): what goes and what stays comes from the app
    /// (`menu::history::delete_text`); Cancel is focused.
    ConfirmDelete,
    /// "Delete this region?" before a `region delete …` line ([`Menu::pending`];
    /// spec 4.7.4 R-2): what goes and what stays from `menu::regions`;
    /// Cancel is focused.
    ConfirmRegionDelete,
    /// "Stop this download?" before a `region cancel …` line; Cancel is
    /// focused.
    ConfirmRegionCancel,
    /// OCW Studio's question when a package with a world patch next to it
    /// opens (spec 14 Phase 16, 16H Q16 (b)): *Load it* (focused) / *Open
    /// without it*; the patch's summary (changes, author, date) comes from
    /// the app (`MenuHooks::text`). Back, Esc and B open without it.
    ConfirmPatch,
}

/// What an item does when selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Close the menu, continue the ride.
    Resume,
    /// Open a sub page.
    Open(Page),
    /// One page up.
    Back,
    /// Run a console command line; `close` = close the menu afterwards.
    Command { line: &'static str, close: bool },
    /// Ask first ([`Page::ConfirmEvent`]), then start the event and close.
    AskEvent(&'static str),
    /// Run the asked line ([`Menu::pending`]) and close the menu.
    RunPending,
    /// Run the asked line and go back one page (the list stays open).
    RunPendingBack,
    /// Run the asked line and go back to the list the ride's pages came
    /// from (deleting a ride: its pages are gone).
    RunPendingLeaveRide,
    /// End the ride ([`EndTo::line`]); first the question while others
    /// ride on this app's server.
    EndRide(EndTo),
    /// While hosting: "Hosting – N riders", opens the rider list.
    Hosting,
    /// Shown dimmed; opens a page that says why.
    Dimmed(Page),
    /// Open a sub page and run a line for it.
    RunOpen(&'static str, sub::Page),
    /// *Ride again* ([`super::room::Again`]).
    RideAgain,
    /// What *Ride again* repeats, but alone.
    AgainAlone,
    /// Answers [`Page::NoTrainer`]: the ride that waits starts.
    RideAnyway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub label: &'static str,
    pub kind: ItemKind,
    /// The platform that shows it (`None`: all).
    pub only: Option<Platform>,
    /// When it is shown (alone, in a shared ride, while hosting).
    pub when: When,
    /// Its picture in the start room's list.
    pub row: Option<RoomRow>,
}

/// How the rider rides now (the app sets it, [`Menu::set_ride_mode`]):
/// the Ride page shows Join and Host alone, Leave in a shared ride, the
/// hosting items while hosting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RideMode {
    #[default]
    Alone,
    /// On another rider's server (Ride → Join, `--server`).
    Joined,
    /// On another rider's server whose connection was lost: the app
    /// rejoins by itself (spec 6.2 *Rejoin*); Ride offers *Stop
    /// reconnecting*.
    Reconnecting,
    /// On this app's own server, with this many riders (the host too).
    Hosting { riders: u32 },
}

/// When an item is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Always,
    Alone,
    Joined,
    /// While rejoining after a lost connection.
    Reconnecting,
    Hosting,
    /// Alone or in a shared ride, not while hosting.
    NotHosting,
    /// The ride can end in the start room ([`Menu::set_ends_in_room`]) …
    EndsInRoom,
    /// … or not: the app has no room (the kiosk, VR).
    NoRoom,
    /// No trainer is chosen (the start room) …
    NoTrainer,
    /// … or one is.
    HasTrainer,
    /// *Ride again* in a room did not start, and its place can be ridden
    /// alone.
    AgainClosed,
    /// So, or a room chosen among the open ones did not take the rider.
    RoomClosed,
}

impl When {
    fn shows(self, menu: &Menu) -> bool {
        let mode = menu.ride;
        let list = menu.room_list.as_ref();
        let missing = list.is_some_and(|l| l.trainer == TrainerNow::Missing);
        match self {
            Self::Always => true,
            Self::EndsInRoom => menu.ends_in_room,
            Self::NoRoom => !menu.ends_in_room,
            Self::NoTrainer => missing,
            Self::HasTrainer => !missing,
            Self::RoomClosed => menu.room_ran || Self::AgainClosed.shows(menu),
            Self::AgainClosed => {
                menu.again_ran && list.is_some_and(|l| l.again.as_ref().is_some_and(|a| a.alone))
            }
            Self::NotHosting => !matches!(mode, RideMode::Hosting { .. }),
            Self::Alone => mode == RideMode::Alone,
            Self::Joined => matches!(mode, RideMode::Joined | RideMode::Reconnecting),
            Self::Reconnecting => mode == RideMode::Reconnecting,
            Self::Hosting => matches!(mode, RideMode::Hosting { .. }),
        }
    }
}

/// The app the menu runs in (spec §14 Phase 10, Q6: the same menu; what a
/// platform cannot do is left out, never replaced by a different menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Platform {
    #[default]
    Desktop,
    /// The browser app: no Quit (the tab closes), no Restart (a reload),
    /// no files (saved rides, GPX, the workouts folder), no Strava, the
    /// workshop locked for anonymous riders, downloads instead of files.
    Browser,
}

impl Platform {
    /// Whether `item` is shown on this platform.
    pub fn shows(self, item: &Item) -> bool {
        item.only.is_none_or(|p| p == self)
    }
}

const fn item(label: &'static str, kind: ItemKind) -> Item {
    Item {
        label,
        kind,
        only: None,
        when: When::Always,
        row: None,
    }
}

/// An item of the start room's list.
const fn room_row(row: RoomRow, label: &'static str, kind: ItemKind) -> Item {
    Item {
        row: Some(row),
        ..item(label, kind)
    }
}

/// `item` shown only `when`.
const fn when(when: When, item: Item) -> Item {
    Item { when, ..item }
}

/// An item only on `platform`.
const fn only(platform: Platform, label: &'static str, kind: ItemKind) -> Item {
    Item {
        label,
        kind,
        only: Some(platform),
        when: When::Always,
        row: None,
    }
}

const BACK: Item = item("Back", ItemKind::Back);

/// The top page (spec §3.2.1): seven items, the ten-foot maximum, so
/// World took Restart's place (Restart is on the Ride page now).
const TOP_ITEMS: &[Item] = &[
    item("Resume", ItemKind::Resume),
    item("Ride", ItemKind::Open(Page::Ride)),
    // The world, its data and its conditions (time, weather).
    item("World", ItemKind::Open(Page::Sub(sub::Page::WorldHome))),
    // The workshop scene (spec §14 Phase 4, 4A): the menu closes, the
    // scene opens; leaving it comes back to this page.
    only(
        Platform::Desktop,
        "Workshop",
        ItemKind::Command {
            line: "workshop open",
            close: true,
        },
    ),
    // The browser's anonymous rider (Q5): the workshop is locked.
    only(
        Platform::Browser,
        "Workshop",
        ItemKind::Open(Page::WorkshopLocked),
    ),
    item("Navi", ItemKind::Open(Page::Navi)),
    item("Settings", ItemKind::Open(Page::Settings)),
    // One of the two (spec 3.2.8): *End ride* where the start room is.
    when(
        When::EndsInRoom,
        only(Platform::Desktop, "End ride", ItemKind::Open(Page::EndRide)),
    ),
    when(
        When::NoRoom,
        only(Platform::Desktop, "Quit", ItemKind::Open(Page::ConfirmQuit)),
    ),
    // The browser has no files: screenshots, videos and the ride's FIT
    // file are downloads (spec §14 Phase 10, B6).
    only(
        Platform::Browser,
        "Captures",
        ItemKind::Open(Page::Captures),
    ),
];
/// Ride page: the events, workouts, shared rides (Join, Leave, Host a
/// ride and the hosting items, by [`RideMode`]) and Restart – at most
/// seven items in every mode. Another ride: World → Change world.
const RIDE_ITEMS: &[Item] = &[
    item("Events", ItemKind::Open(Page::Events)),
    item("Workouts", ItemKind::Open(Page::Sub(sub::Page::Workouts))),
    when(
        When::Alone,
        item("Join a ride", ItemKind::Open(Page::Sub(sub::Page::Join))),
    ),
    // The rejoin after a lost connection (spec 6.2 *Rejoin*): ride on
    // alone (offline) instead of trying again and again.
    when(
        When::Reconnecting,
        item(
            "Stop reconnecting",
            ItemKind::Command {
                line: "net.reconnect stop",
                close: true,
            },
        ),
    ),
    when(
        When::Joined,
        item(
            "Leave shared ride",
            ItemKind::Command {
                line: "leave",
                close: true,
            },
        ),
    ),
    when(
        When::Alone,
        only(
            Platform::Desktop,
            "Host a ride",
            ItemKind::Open(Page::Sub(sub::Page::HostWorld)),
        ),
    ),
    // Browsers cannot open a server port: dimmed, with the reason.
    only(
        Platform::Browser,
        "Host a ride",
        ItemKind::Dimmed(Page::HostBrowser),
    ),
    // The Strava recording (spec §2.8.1 ST1, the same as S; in both apps
    // since v4.81: its files go to the activities folder). Not while
    // hosting: that page has its seven items (S and the pad button work
    // there too).
    when(
        When::NotHosting,
        item(
            "Strava recording",
            ItemKind::Command {
                line: "strava.record",
                close: true,
            },
        ),
    ),
    when(When::Hosting, item("Hosting", ItemKind::Hosting)),
    when(
        When::Hosting,
        item(
            "Show join link",
            ItemKind::Open(Page::Sub(sub::Page::HostLink)),
        ),
    ),
    when(
        When::Hosting,
        item(
            "Stop hosting",
            ItemKind::Command {
                line: "host stop",
                close: false,
            },
        ),
    ),
    only(
        Platform::Desktop,
        "Restart",
        ItemKind::Open(Page::ConfirmRestart),
    ),
    BACK,
];
/// The local race's entry (in imperial units: [`race_label`]).
pub const RACE_LABEL: &str = "Race: 1 lap / 5 km, 5 bots";

/// [`RACE_LABEL`] in the rider's units.
pub fn race_label(units: ocw_render::hud::Units) -> String {
    RACE_LABEL.replace(
        "5 km",
        &match units {
            ocw_render::hud::Units::Metric => "5 km".into(),
            imperial => imperial.distance_text(5000.0, 1),
        },
    )
}

/// Ride → Events: local events (spec §2.3), started as console commands
/// after a confirmation (the menu closes so the countdown is visible).
const EVENT_LIST_ITEMS: &[Item] = &[
    item(RACE_LABEL, ItemKind::AskEvent("event race --bots 5")),
    item(
        "Group ride at 150 W",
        ItemKind::AskEvent("event group --watts 150"),
    ),
    item("Time trial vs your ghost", ItemKind::AskEvent("event tt")),
    item(
        "End the event",
        ItemKind::Command {
            line: "event cancel",
            close: true,
        },
    ),
    BACK,
];
const HOST_BROWSER_ITEMS: &[Item] = &[BACK];
const NAVI_ITEMS: &[Item] = &[
    // The routes of the world (the package's and the route library's):
    // both apps (spec 2.7 Q1 (a): in the browser another route starts the
    // page again on it). The rides and GPX files are files, Strava goes
    // through the backend (Phase 5): desktop only.
    item("Routes", ItemKind::Open(Page::Sub(sub::Page::Routes))),
    only(
        Platform::Desktop,
        "Rides",
        ItemKind::Open(Page::Sub(sub::Page::Rides)),
    ),
    // The training history (spec §14 Phase 7): both apps (the browser
    // keeps it in localStorage).
    item(
        "Training history",
        ItemKind::Open(Page::Sub(sub::Page::History)),
    ),
    only(
        Platform::Desktop,
        "GPX import",
        ItemKind::Open(Page::Sub(sub::Page::GpxImport)),
    ),
    // The Strava account page lives here (Settings is full, ten-foot rule).
    only(
        Platform::Desktop,
        "Strava",
        ItemKind::Open(Page::Sub(sub::Page::Strava)),
    ),
    // Who rides here, where, who flies, who is hurt (spec §14 Phase 13E).
    item(
        "Riders in this ride",
        ItemKind::Open(Page::Sub(sub::Page::RiderList)),
    ),
    // The time machine moved to World → Time (a condition of the world).
    BACK,
];
const SETTINGS_ITEMS: &[Item] = &[
    // Sign-in (spec §9.1) on both apps. The desktop's rider profiles
    // (riders.toml) moved onto the Account page (and stay in the
    // Workshop): the page has seven items, the ten-foot maximum.
    item("Account", ItemKind::Open(Page::Sub(sub::Page::Account))),
    // The input mapping (spec 3.2.5) is the second row of Controls; the
    // label says so (Settings has seven items, the ten-foot maximum).
    item(
        "Controls, input mapping",
        ItemKind::Open(Page::Sub(sub::Page::Controls)),
    ),
    // One Devices page (decision of 2026-12-11; spec 3.2.1 *Devices*):
    // Trainer, Heart rate, Steering, ANT+ and Search for devices (console
    // `menu devices`, `menu trainer`, `menu hr`, `menu steering`).
    item("Devices", ItemKind::Open(Page::Sub(sub::Page::Devices))),
    // Voice chat is on the Audio page now (Audio, voice → Voice; console
    // `menu voice`; the ten-foot maximum of seven items).
    item("Audio, voice", ItemKind::Open(Page::Sub(sub::Page::Audio))),
    // Traffic is on the World page (World → Traffic, next to Time and
    // Weather; console `menu traffic`; spec 3.4.2 Q1).
    item("Display", ItemKind::Open(Page::Sub(sub::Page::Display))),
    BACK,
];
/// The workshop app's top page (spec 14 Phase 4, 4Q): no ride, no world –
/// the workshop, the dressing room, the rider profiles and the settings.
pub const WORKSHOP_TOP_ITEMS: &[Item] = &[
    item(
        "Workshop",
        ItemKind::Command {
            line: "workshop open",
            close: true,
        },
    ),
    item(
        "Dressing room",
        ItemKind::Command {
            line: "workshop.dress character",
            close: true,
        },
    ),
    item("Riders", ItemKind::Open(Page::Sub(sub::Page::Riders))),
    item("Settings", ItemKind::Open(Page::Settings)),
];
/// The workshop app's Settings page (4Q): the account, the controls and
/// the display; no trainer, audio or voice.
pub const WORKSHOP_SETTINGS_ITEMS: &[Item] = &[
    item("Account", ItemKind::Open(Page::Sub(sub::Page::Account))),
    item(
        "Controls, input mapping",
        ItemKind::Open(Page::Sub(sub::Page::Controls)),
    ),
    item("Display", ItemKind::Open(Page::Sub(sub::Page::Display))),
    BACK,
];
/// The browser's downloads (spec §14 Phase 10, B6; art project §2.1:
/// timestamped names, the ISO time in the HUD).
const CAPTURE_ITEMS: &[Item] = &[
    item(
        "Screenshot",
        ItemKind::Command {
            line: "screenshot",
            close: true,
        },
    ),
    item(
        "Video: start / stop",
        ItemKind::Command {
            line: "video toggle",
            close: true,
        },
    ),
    item(
        "Download this ride (FIT)",
        ItemKind::Command {
            line: "ride.save",
            close: false,
        },
    ),
    // The one folder for everything (spec §2.8.1, v4.82): the File
    // System Access API's picker (a key press is the gesture it needs);
    // the Strava recordings in their own folders, screenshots and photos
    // by day – else downloads.
    item(
        "Activities folder: choose",
        ItemKind::Command {
            line: "activities.folder choose",
            close: false,
        },
    ),
    // Full screen (spec §3.2.3): the Fullscreen API where the browser has
    // it (the tap is the gesture it needs); on the iPhone, which has none,
    // the command says how to add the page to the home screen.
    item(
        "Full screen",
        ItemKind::Command {
            line: "fullscreen toggle",
            close: true,
        },
    ),
    BACK,
];
const LOCKED_ITEMS: &[Item] = &[BACK];
const RESTART_ITEMS: &[Item] = &[
    item(
        "Restart now",
        ItemKind::Command {
            line: "reset",
            close: false,
        },
    ),
    item("Cancel", ItemKind::Back),
];
const QUIT_ITEMS: &[Item] = &[
    item(
        "Quit now",
        ItemKind::Command {
            line: "quit",
            close: false,
        },
    ),
    item("Cancel", ItemKind::Back),
];
const END_RIDE_ITEMS: &[Item] = &[
    item("Back to the room", ItemKind::EndRide(EndTo::Room)),
    item("Quit the app", ItemKind::EndRide(EndTo::Quit)),
    item("Cancel", ItemKind::Back),
];
const END_HOSTED_ITEMS: &[Item] = &[
    item("End it for everyone", ItemKind::RunPending),
    item("Cancel", ItemKind::Back),
];
const JOIN_OPENED_ITEMS: &[Item] = &[
    item("End this ride and join", ItemKind::RunPending),
    item("Ride on", ItemKind::Resume),
];
const RIDE_ENDED_ITEMS: &[Item] = &[
    item("Back to the room", ItemKind::EndRide(EndTo::Room)),
    item(
        "Ride again",
        ItemKind::Command {
            line: super::room::AGAIN,
            close: true,
        },
    ),
    item("Ride on", ItemKind::Resume),
];
const LOADING_ITEMS: &[Item] = &[item("Cancel", ItemKind::Back)];
const NOT_STARTED_ITEMS: &[Item] = &[
    // *Ride again* in a room that is closed (spec 3.2.8).
    when(
        When::AgainClosed,
        item("The same place alone", ItemKind::AgainAlone),
    ),
    when(
        When::RoomClosed,
        item(
            "Open rooms",
            ItemKind::Open(Page::Sub(sub::Page::OpenRooms)),
        ),
    ),
    item("Close", ItemKind::Resume),
];
/// The start room's list (spec 3.2.8): seven rows, the ten-foot maximum.
/// While no trainer is chosen *Connect your trainer* is first instead of
/// the sixth row.
const ROOM_ITEMS: &[Item] = &[
    when(
        When::NoTrainer,
        room_row(RoomRow::Connect, "Connect your trainer", CONNECT_TRAINER),
    ),
    room_row(RoomRow::Again, "Ride again", ItemKind::RideAgain),
    room_row(
        RoomRow::Where,
        "Where to ride",
        ItemKind::Open(Page::Sub(sub::Page::Worlds)),
    ),
    room_row(
        RoomRow::Rooms,
        "Open rooms",
        ItemKind::Open(Page::Sub(sub::Page::OpenRooms)),
    ),
    room_row(
        RoomRow::Planned,
        "Planned rides",
        ItemKind::Open(Page::Sub(sub::Page::PlannedRides)),
    ),
    room_row(
        RoomRow::Workshop,
        "Workshop",
        ItemKind::Command {
            line: "workshop open",
            close: true,
        },
    ),
    when(
        When::HasTrainer,
        room_row(
            RoomRow::Trainer,
            "Trainer & sensors",
            ItemKind::Open(Page::Sub(sub::Page::Devices)),
        ),
    ),
    room_row(RoomRow::More, "More", ItemKind::Open(Page::RoomMore)),
];
/// The search for devices, already running.
const CONNECT_TRAINER: ItemKind = ItemKind::RunOpen("devices.scan", sub::Page::DeviceSearch);
/// The label of *Ride again* while there is nothing to repeat.
pub const FIRST_RIDE: &str = "First ride";
const ROOM_MORE_ITEMS: &[Item] = &[
    item("My rides", ItemKind::Open(Page::Sub(sub::Page::History))),
    item("Settings", ItemKind::Open(Page::Settings)),
    item("Account", ItemKind::Open(Page::Sub(sub::Page::Account))),
    only(
        Platform::Desktop,
        "Quit",
        ItemKind::Command {
            line: super::room::QUIT,
            close: false,
        },
    ),
    BACK,
];
const NO_TRAINER_ITEMS: &[Item] = &[
    when(When::NoTrainer, item("Connect trainer", CONNECT_TRAINER)),
    when(
        When::NoTrainer,
        item("Ride with the test rider", ItemKind::RideAnyway),
    ),
    when(When::HasTrainer, item("Ride now", ItemKind::RideAnyway)),
    item("Cancel", ItemKind::Back),
];
const WAIT_TRAINER_ITEMS: &[Item] = &[
    item(
        "Ride without it",
        ItemKind::Command {
            line: super::room::WITHOUT_TRAINER,
            close: true,
        },
    ),
    item(
        "Back to the room",
        ItemKind::Command {
            line: super::room::TO_ROOM,
            close: true,
        },
    ),
];
const SWITCH_ITEMS: &[Item] = &[
    item("Ride now", ItemKind::RunPending),
    item("Cancel", ItemKind::Back),
];
/// *Change the ride?* in a shared ride for a start alone: what happens to
/// the shared ride (spec 3.2.1 *A start picked in a shared ride*).
const LEAVE_SHARED_TEXT: &[&str] = &[
    "You leave the shared ride and ride there alone. The ride so far is saved and the new one starts at once. Devices stay connected.",
];
/// *Ride there?* in the start room: no ride ends for it.
const FROM_ROOM_TEXT: &[&str] = &["The ride starts as soon as its roads are loaded."];
/// The trust dialog (spec §4.7 *User keys*). Cancel is focused: trusting
/// a key needs a deliberate choice; Back, Esc and B cancel too. The
/// commands close the menu themselves (leaving the dialog otherwise
/// declines).
const TRUST_ITEMS: &[Item] = &[
    item(
        "Trust this key",
        ItemKind::Command {
            line: "world trust accept",
            close: false,
        },
    ),
    // Loads without remembering the key (until the app quits).
    item(
        "Load once",
        ItemKind::Command {
            line: "world trust once",
            close: false,
        },
    ),
    item("Cancel", ItemKind::Back),
];
/// OCW Studio's patch question (spec 16H Q16 (b)). *Load it* is focused:
/// the patch next to a package is most often the user's own earlier work,
/// and Enter keeps what the studio did before the question; Back, Esc and
/// B open without it (nothing is changed on disk either way). The
/// commands close the menu themselves.
const PATCH_ITEMS: &[Item] = &[
    item(
        "Load it",
        ItemKind::Command {
            line: "studio patch load",
            close: false,
        },
    ),
    item(
        "Open without it",
        ItemKind::Command {
            line: "studio patch skip",
            close: false,
        },
    ),
];
const FORGET_ITEMS: &[Item] = &[
    item("Remove the key", ItemKind::RunPendingBack),
    item("Cancel", ItemKind::Back),
];
const DELETE_ITEMS: &[Item] = &[
    item("Delete the ride", ItemKind::RunPendingLeaveRide),
    item("Cancel", ItemKind::Back),
];
const REGION_DELETE_ITEMS: &[Item] = &[
    item("Delete the region", ItemKind::RunPendingLeaveRide),
    item("Cancel", ItemKind::Back),
];
const REGION_CANCEL_ITEMS: &[Item] = &[
    item("Stop and remove it", ItemKind::RunPendingLeaveRide),
    item("Cancel", ItemKind::Back),
];
const EVENT_ITEMS: &[Item] = &[
    item("Start now", ItemKind::RunPending),
    // The organiser's rules of the event (spec §14 Phase 12 K6).
    item(
        "Organiser rules",
        ItemKind::Open(Page::Sub(sub::Page::EventRules)),
    ),
    item("Cancel", ItemKind::Back),
];

/// Title, description paragraphs (wrapped to the panel), items and the initially focused item of a page.
pub struct PageDef {
    pub title: &'static str,
    pub text: &'static [&'static str],
    pub items: &'static [Item],
    pub initial_focus: usize,
}

impl Page {
    pub fn def(self) -> PageDef {
        match self {
            Page::Top => PageDef {
                title: "Open Cycling World",
                text: &[],
                items: TOP_ITEMS,
                initial_focus: 0,
            },
            Page::Ride => PageDef {
                title: "Ride",
                // Seven items in every mode (with Strava): no room for a text.
                text: &[],
                items: RIDE_ITEMS,
                initial_focus: 0,
            },
            Page::Events => PageDef {
                title: "Events",
                text: &[
                    "Local events start on the line with 3-2-1-GO and end with results; a time trial races your ghost.",
                ],
                items: EVENT_LIST_ITEMS,
                initial_focus: 0,
            },
            Page::HostBrowser => PageDef {
                title: "Host a ride",
                text: &[
                    "Hosting needs the desktop app (browsers can't open a server port). Join a shared ride here with its https:// link.",
                ],
                items: HOST_BROWSER_ITEMS,
                initial_focus: 0,
            },
            Page::Navi => PageDef {
                title: "Navi",
                text: &[
                    "Routes of this world, your saved rides and training history, GPX import onto the roads of the loaded world package.",
                ],
                items: NAVI_ITEMS,
                initial_focus: 0,
            },
            Page::Settings => PageDef {
                title: "Settings",
                text: &[
                    "Saved in ocw.toml (in the browser: this browser; console: set, get, riders.*, audio.*).",
                ],
                items: SETTINGS_ITEMS,
                initial_focus: 0,
            },
            // The rows are dynamic (`Menu::refresh`); Back is added after them.
            Page::Sub(p) => PageDef {
                title: p.title(),
                text: p.notes(),
                items: &[],
                initial_focus: 0,
            },
            Page::ConfirmRestart => PageDef {
                title: "Restart?",
                text: &["Start everything again as at program start. The ride is saved first."],
                items: RESTART_ITEMS,
                // Cancel: a double press does not restart by accident.
                initial_focus: 1,
            },
            Page::ConfirmQuit => PageDef {
                title: "Quit?",
                text: &["The ride is saved, then the app exits."],
                items: QUIT_ITEMS,
                initial_focus: 1,
            },
            Page::EndRide => PageDef {
                title: "End ride?",
                // Whether it is saved, and what a shared ride does: from
                // the app.
                text: &[],
                items: END_RIDE_ITEMS,
                // Cancel, as on every question that ends something.
                initial_focus: 2,
            },
            Page::ConfirmEndHosted => PageDef {
                title: "End the shared ride?",
                // How many riders are disconnected: from the app.
                text: &[],
                items: END_HOSTED_ITEMS,
                initial_focus: 1,
            },
            Page::JoinOpened => PageDef {
                title: "Leave this ride?",
                // Which ride opens, what becomes of this one: from the app.
                text: &[],
                items: JOIN_OPENED_ITEMS,
                initial_focus: 1,
            },
            Page::RideEnded => PageDef {
                title: "You finished the route",
                text: &[],
                items: RIDE_ENDED_ITEMS,
                // *Ride on*: the card comes by itself, and a key pressed for
                // something else in that moment must not end the ride.
                initial_focus: 2,
            },
            // The strip has no title: its line says the place.
            Page::LoadingRide => PageDef {
                title: "",
                text: &[],
                items: LOADING_ITEMS,
                initial_focus: 0,
            },
            Page::NotStarted => PageDef {
                title: "The ride did not start",
                text: &[],
                items: NOT_STARTED_ITEMS,
                initial_focus: 0,
            },
            Page::Room => PageDef {
                title: "Open Cycling World",
                // Who rides: from the app.
                text: &[],
                items: ROOM_ITEMS,
                initial_focus: 0,
            },
            Page::RoomMore => PageDef {
                title: "More",
                text: &[],
                items: ROOM_MORE_ITEMS,
                initial_focus: 0,
            },
            Page::NoTrainer => PageDef {
                title: "Your trainer",
                // What is connected: from the app.
                text: &[],
                items: NO_TRAINER_ITEMS,
                initial_focus: 0,
            },
            Page::WaitTrainer => PageDef {
                title: "Waiting for your trainer",
                text: &[],
                items: WAIT_TRAINER_ITEMS,
                initial_focus: 0,
            },
            Page::ConfirmSwitch => PageDef {
                title: "Change the ride?",
                text: &[
                    "The ride so far is saved and the new one starts at once. Devices stay connected.",
                ],
                items: SWITCH_ITEMS,
                initial_focus: 1,
            },
            Page::Captures => PageDef {
                title: "Captures",
                text: &[
                    "Downloads named with the time: a screenshot (JPEG with its time), a video of the ride (WebM), this ride as a FIT file.",
                ],
                items: CAPTURE_ITEMS,
                initial_focus: 0,
            },
            Page::WorkshopLocked => PageDef {
                title: "Workshop",
                text: &[ocw_core::character::LOCKED_MIRROR],
                items: LOCKED_ITEMS,
                initial_focus: 0,
            },
            Page::ConfirmTrust => PageDef {
                title: "Trust this world's key?",
                // The world, the signer and the fingerprint: from the
                // app's request (`menu::trust`).
                text: &[],
                items: TRUST_ITEMS,
                initial_focus: 2,
            },
            Page::ConfirmPatch => PageDef {
                title: "Load this world's patch?",
                // The patch's changes, author, date: from the app.
                text: &[],
                items: PATCH_ITEMS,
                initial_focus: 0,
            },
            Page::ConfirmForget => PageDef {
                title: "Remove this key?",
                text: &[
                    "Worlds signed with it are asked about again before they load. Official worlds are not affected.",
                ],
                items: FORGET_ITEMS,
                initial_focus: 1,
            },
            Page::ConfirmDelete => PageDef {
                title: "Delete this ride?",
                // Which ride, what goes and what stays: from the app.
                text: &[],
                items: DELETE_ITEMS,
                initial_focus: 1,
            },
            Page::ConfirmRegionDelete => PageDef {
                title: "Delete this region?",
                // Which region, what stays: from `menu::regions`.
                text: &[],
                items: REGION_DELETE_ITEMS,
                initial_focus: 1,
            },
            Page::ConfirmRegionCancel => PageDef {
                title: "Stop this download?",
                text: &[],
                items: REGION_CANCEL_ITEMS,
                initial_focus: 1,
            },
            Page::ConfirmEvent => PageDef {
                title: "Start the event?",
                text: &[
                    "You are moved to the start line for the countdown; a running event ends. The ride recording goes on.",
                ],
                items: EVENT_ITEMS,
                initial_focus: 2,
            },
        }
    }
}

impl Page {
    /// A page the app shows by itself, alone ([`Action::Show`]).
    pub fn alone(self) -> bool {
        matches!(
            self,
            Page::LoadingRide | Page::NotStarted | Page::RideEnded | Page::WaitTrainer
        )
    }
}

/// One open page: which, the focused item, the shown part of a paged list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Level {
    page: Page,
    focus: usize,
    /// Page of a paged list (0 = the first [`PAGE_ROWS`] rows).
    scroll: usize,
    /// Opened over the workshop ([`Action::OverWorkshop`]).
    over: bool,
}

/// An item of a page as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// A row of a [`Page::Sub`] page.
    Row(usize),
    /// An item of a fixed page (index into [`Menu::items`]).
    Item(usize),
    Prev,
    Next,
    Back,
}

/// Whether a line of *Change the ride?* starts a ride alone: a world of
/// the list or a place, but not a place in a room of the server.
fn starts_alone(line: &str) -> bool {
    match line.split_whitespace().next() {
        Some(super::streamed::OPEN_COMMAND) => true,
        Some(super::places::GO_COMMAND) => !line.contains(" --room "),
        _ => false,
    }
}

/// The menu: closed, or a stack of open pages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menu {
    stack: Vec<Level>,
    /// The rows of the current [`Page::Sub`] (refreshed by `apply_with`).
    rows: Vec<Row>,
    /// The command line [`Page::ConfirmSwitch`] runs when confirmed.
    pending: Option<String>,
    /// Which app's items are shown.
    platform: Platform,
    /// Alone, joined or hosting (the Ride page's items).
    ride: RideMode,
    /// The items a page has room for (touch mode in a short window, spec
    /// 3.2.2): lists longer than that are paged earlier. `None`: the
    /// ten-foot rule's [`MAX_ITEMS`].
    room: Option<usize>,
    /// The browser's workshop app (spec 14 Phase 4, 4Q): no ride – its
    /// top page and Settings page have only what the app has
    /// ([`WORKSHOP_TOP_ITEMS`], [`WORKSHOP_SETTINGS_ITEMS`]).
    workshop_app: bool,
    /// The ride can end in the start room (spec 3.2.8): the top page's
    /// last row is *End ride*, not *Quit*.
    ends_in_room: bool,
    /// The start room's list (spec 3.2.8); `None`: the rider is in a ride.
    room_list: Option<RoomList>,
    /// The focus of its list when it was last open.
    room_focus: usize,
    /// The rider answered [`Page::NoTrainer`]: asked once per start.
    trainer_asked: bool,
    /// The last ride started from the room was *Ride again*.
    again_ran: bool,
    /// ... was a room of the server.
    room_ran: bool,
    /// The card opened last ([`sub::Page::OpenRoom`],
    /// [`sub::Page::PlannedRide`]): Back leads to its row, wherever the list
    /// has it now.
    last_card: Option<sub::Page>,
    /// The line that waited on the page under [`Page::NoTrainer`].
    asked_under: Option<String>,
}

impl Menu {
    /// A closed menu for `platform`.
    pub fn for_platform(platform: Platform) -> Self {
        Self {
            platform,
            ..Self::default()
        }
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// How the rider rides now (the app sets it every frame).
    pub fn set_ride_mode(&mut self, mode: RideMode) {
        if self.ride == mode {
            return;
        }
        self.ride = mode;
        // The Ride page's items changed: keep the focus on the page.
        let n = self.item_count();
        if n > 0 && self.focus() >= n {
            self.set_focus(n - 1);
        }
    }

    pub fn ride_mode(&self) -> RideMode {
        self.ride
    }

    /// The ride can end in the start room: *End ride* instead of *Quit*
    /// (the app sets it every frame, spec 3.2.8).
    pub fn set_ends_in_room(&mut self, on: bool) {
        self.ends_in_room = on;
    }

    /// The rider is in the start room, whose list shows this (the app sets
    /// it every frame); `None`: in a ride. Coming into the room or leaving
    /// it, the pages of the other place go.
    pub fn set_room_list(&mut self, list: Option<RoomList>) {
        if self.room_list == list {
            return;
        }
        let row = self.focused_row();
        if self.room_list.is_some() != list.is_some() {
            self.clear();
            self.room_focus = 0;
        }
        self.room_list = list;
        // A trainer that comes or goes moves the rows: the focus stays on
        // its own.
        if let Some(row) = row
            && self.page() == Some(Page::Room)
        {
            let row = match row {
                RoomRow::Connect | RoomRow::Trainer => [RoomRow::Connect, RoomRow::Trainer],
                r => [r, r],
            };
            let at = self.slots().iter().position(|s| match s {
                Slot::Item(k) => self.items()[*k].row.is_some_and(|r| row.contains(&r)),
                _ => false,
            });
            self.set_focus(at.unwrap_or(0));
        }
        let n = self.item_count();
        if n > 0 && self.focus() >= n {
            self.set_focus(n - 1);
        }
    }

    pub fn room_list(&self) -> Option<&RoomList> {
        self.room_list.as_ref()
    }

    /// The focused row of the start room's list.
    pub fn focused_row(&self) -> Option<RoomRow> {
        match (self.page(), self.slots().get(self.focus())) {
            (Some(Page::Room), Some(Slot::Item(k))) => self.items().get(*k)?.row,
            _ => None,
        }
    }

    /// The rows of the start room's list as shown (`None`: Previous, Next).
    pub fn room_rows(&self) -> Vec<Option<RoomRow>> {
        if self.page() != Some(Page::Room) {
            return Vec::new();
        }
        let items = self.items();
        self.slots()
            .into_iter()
            .map(|s| match s {
                Slot::Item(k) => items[k].row,
                _ => None,
            })
            .collect()
    }

    /// The page every other one lies on: the room's list, or the ride's
    /// top page.
    fn base(&self) -> Page {
        if self.room_list.is_some() {
            Page::Room
        } else {
            Page::Top
        }
    }

    /// Closes everything, the start room's list too (the workshop has the
    /// room, or a ride starts).
    pub fn hide(&mut self) {
        self.clear();
    }

    /// Everything closed, nothing pending. The start room's list opens
    /// again on the row it was left on.
    fn clear(&mut self) {
        if let Some(l) = self.stack.first().filter(|l| l.page == Page::Room) {
            self.room_focus = l.focus;
        }
        self.stack.clear();
        self.rows.clear();
        self.pending = None;
    }

    /// The title of the current page: its own, but *Change the ride?* has
    /// no ride to change in the start room.
    pub fn title(&self) -> &'static str {
        match self.page() {
            Some(Page::ConfirmSwitch) if self.room_list.is_some() => "Ride there?",
            Some(p) => p.def().title,
            None => "",
        }
    }

    /// How many items a page has room for (the renderer measures it in
    /// touch mode, where every row is at least a finger high – spec 3.2.2
    /// *Touch mode*): a list with more rows is paged earlier, with fewer
    /// rows per page, instead of shrinking its rows. `None` (or room for
    /// [`MAX_ITEMS`]): the ten-foot rule's paging. The rows shown keep
    /// their place: the page turns to the one with the first row seen.
    pub fn set_room(&mut self, room: Option<usize>) {
        let room = room.filter(|r| *r < MAX_ITEMS);
        if self.room == room {
            return;
        }
        let first = self.slots().into_iter().find_map(|s| match s {
            Slot::Row(i) | Slot::Item(i) => Some(i),
            _ => None,
        });
        self.room = room;
        if let Some(first) = first {
            let per = match self.page() {
                Some(Page::Sub(_)) => self.page_rows(),
                _ => self.fixed_rows(),
            };
            let pages = self.list_pages();
            if let Some(l) = self.stack.last_mut() {
                l.scroll = if pages > 1 {
                    (first / per).min(pages - 1)
                } else {
                    0
                };
            }
        }
        let n = self.item_count();
        if n > 0 && self.focus() >= n {
            self.set_focus(n - 1);
        }
    }

    /// The room set by [`Menu::set_room`].
    pub fn room(&self) -> Option<usize> {
        self.room
    }

    /// Rows per page of a paged list: [`PAGE_ROWS`], fewer where the page
    /// has less room (with Previous, Next and Back; at least one).
    fn page_rows(&self) -> usize {
        match self.room {
            Some(r) => r.saturating_sub(3).clamp(1, PAGE_ROWS),
            None => PAGE_ROWS,
        }
    }

    pub fn is_open(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Whether the menu lies over the workshop, which stays as it is
    /// ([`Action::OverWorkshop`]).
    pub fn over_workshop(&self) -> bool {
        self.stack.first().is_some_and(|l| l.over)
    }

    /// Whether a page is open that the rider opened: not the start room's
    /// list, which is always there, nor its loading strip.
    pub fn on_a_page(&self) -> bool {
        self.is_open() && !matches!(self.page(), Some(Page::Room | Page::LoadingRide))
    }

    /// Every row of the current sub page, on all pages of a paged list
    /// (what the menu shows a page of; tests look across the pages).
    pub fn all_rows(&self) -> &[Row] {
        &self.rows
    }

    /// The current page, if open.
    pub fn page(&self) -> Option<Page> {
        self.stack.last().map(|l| l.page)
    }

    /// The focused item index on the current page.
    pub fn focus(&self) -> usize {
        self.stack.last().map_or(0, |l| l.focus)
    }

    /// Pages from the top page to the current one.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The line a confirmation page would run.
    pub fn pending(&self) -> Option<&str> {
        self.pending.as_deref()
    }

    /// The text of the current page: its own, but *Change the ride?* says
    /// that a start alone leaves the shared ride the rider is in.
    pub fn text(&self) -> &'static [&'static str] {
        let shared = matches!(self.ride, RideMode::Joined | RideMode::Reconnecting);
        match self.page() {
            Some(Page::ConfirmSwitch) if self.room_list.is_some() => FROM_ROOM_TEXT,
            // Its list says it (`menu::where_to_ride`).
            Some(Page::Sub(sub::Page::Worlds)) if self.room_list.is_some() => &[],
            Some(Page::ConfirmSwitch) if shared && self.pending().is_some_and(starts_alone) => {
                LEAVE_SHARED_TEXT
            }
            Some(p) => p.def().text,
            None => &[],
        }
    }

    /// The workshop app's menu (spec 14 Phase 4, 4Q): its own top and
    /// Settings pages.
    pub fn set_workshop_app(&mut self, on: bool) {
        self.workshop_app = on;
    }

    pub fn workshop_app(&self) -> bool {
        self.workshop_app
    }

    /// Whether this app has the page `p`: the workshop app keeps its riders
    /// in the page's storage, the browser app has none.
    fn has(&self, p: sub::Page) -> bool {
        let riders = matches!(p, sub::Page::Riders | sub::Page::Rider(_));
        p.on(self.platform) || (self.workshop_app && riders)
    }

    /// The items of the current fixed page this platform shows.
    pub fn items(&self) -> Vec<Item> {
        self.page().map_or_else(Vec::new, |p| {
            let items = match p {
                Page::Top if self.workshop_app => WORKSHOP_TOP_ITEMS,
                Page::Settings if self.workshop_app => WORKSHOP_SETTINGS_ITEMS,
                _ => p.def().items,
            };
            items
                .iter()
                .filter(|i| self.platform.shows(i) && i.when.shows(self))
                .copied()
                .collect()
        })
    }

    fn scroll(&self) -> usize {
        self.stack.last().map_or(0, |l| l.scroll)
    }

    /// Columns of the current page if it is a grid (the weather presets,
    /// spec §14 Phase 9, S5).
    pub fn grid_columns(&self) -> Option<usize> {
        match self.page() {
            Some(Page::Sub(p)) => p.grid_columns(),
            _ => None,
        }
    }

    /// Pages of the current list (1 if it is not paged; a grid is never
    /// paged). A fixed page is paged only in touch mode, when it has more
    /// items than the room (spec 3.2.2).
    pub fn list_pages(&self) -> usize {
        if !matches!(self.page(), Some(Page::Sub(_))) {
            let n = self.items().len();
            return match self.room {
                Some(r) if n > r => n.div_ceil(self.fixed_rows()),
                _ => 1,
            };
        }
        // All rows and Back fit on one page?
        let fits = self.rows.len() < self.room.unwrap_or(MAX_ITEMS);
        if fits || self.grid_columns().is_some() {
            1
        } else {
            self.rows.len().div_ceil(self.page_rows())
        }
    }

    /// Items per page of a paged fixed page: the room less Previous and
    /// Next (its own Back is one of its items).
    fn fixed_rows(&self) -> usize {
        self.room.map_or(MAX_ITEMS, |r| r.saturating_sub(2).max(1))
    }

    /// The items of the current page: a [`Page::Sub`] page's rows and
    /// Back, or one page of rows, Previous / Next and Back; a fixed page's
    /// items, or one page of them with Previous / Next.
    fn slots(&self) -> Vec<Slot> {
        if !matches!(self.page(), Some(Page::Sub(_))) {
            let n = self.items().len();
            let pages = self.list_pages();
            if pages == 1 {
                return (0..n).map(Slot::Item).collect();
            }
            let p = self.scroll().min(pages - 1);
            let per = self.fixed_rows();
            let mut out: Vec<Slot> = (p * per..(p * per + per).min(n)).map(Slot::Item).collect();
            if p > 0 {
                out.push(Slot::Prev);
            }
            if p + 1 < pages {
                out.push(Slot::Next);
            }
            return out;
        }
        let n = self.rows.len();
        let pages = self.list_pages();
        if pages == 1 {
            return (0..n).map(Slot::Row).chain([Slot::Back]).collect();
        }
        let p = self.scroll().min(pages - 1);
        let per = self.page_rows();
        let mut out: Vec<Slot> = (p * per..(p * per + per).min(n)).map(Slot::Row).collect();
        if p > 0 {
            out.push(Slot::Prev);
        }
        if p + 1 < pages {
            out.push(Slot::Next);
        }
        out.push(Slot::Back);
        out
    }

    /// For each item of the current [`Page::Sub`] page, the row it shows
    /// (`None`: Previous, Next, Back) – the rider list's markers follow
    /// their rows over the list's pages.
    pub fn shown_rows(&self) -> Vec<Option<usize>> {
        match self.page() {
            Some(Page::Sub(_)) => self
                .slots()
                .into_iter()
                .map(|s| match s {
                    Slot::Row(i) => Some(i),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Number of focusable items on the current page.
    pub fn item_count(&self) -> usize {
        match self.page() {
            Some(_) => self.slots().len(),
            None => 0,
        }
    }

    /// Which items of the current page are dimmed (rows that do nothing:
    /// not available yet, or not the rider's to change).
    pub fn dimmed(&self) -> Vec<bool> {
        match self.page() {
            Some(Page::Sub(_)) => self
                .slots()
                .into_iter()
                .map(|s| match s {
                    Slot::Row(i) => self.rows[i].confirm == Some(Activate::Disabled),
                    _ => false,
                })
                .collect(),
            _ => {
                let items = self.items();
                self.slots()
                    .into_iter()
                    .map(|s| match s {
                        Slot::Item(k) => matches!(items[k].kind, ItemKind::Dimmed(_)),
                        _ => false,
                    })
                    .collect()
            }
        }
    }

    /// The items of the current page that are text fields (their row
    /// starts typing: [`super::inplace::starts_typing`]) – a touch
    /// there raises the browser's on-screen keyboard (spec 3.2.1 *Text
    /// fields*).
    pub fn text_rows(&self) -> Vec<usize> {
        match self.page() {
            Some(Page::Sub(_)) => self
                .slots()
                .into_iter()
                .enumerate()
                .filter_map(|(k, s)| match s {
                    Slot::Row(i) => self.rows[i]
                        .confirm
                        .as_ref()
                        .is_some_and(super::inplace::starts_typing)
                        .then_some(k),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The item labels of the current page, as the menu shows them: value
    /// rows as "Label:  < value >".
    pub fn labels(&self) -> Vec<String> {
        match self.page() {
            Some(Page::Sub(_)) => {
                let pages = self.list_pages();
                let p = self.scroll().min(pages - 1) + 1;
                self.slots()
                    .into_iter()
                    .map(|s| match s {
                        Slot::Row(i) => row_label(&self.rows[i]),
                        Slot::Prev => format!("Previous ({p}/{pages})"),
                        Slot::Next => format!("Next ({p}/{pages})"),
                        Slot::Back | Slot::Item(_) => "Back".to_string(),
                    })
                    .collect()
            }
            _ => {
                let pages = self.list_pages();
                let p = self.scroll().min(pages - 1) + 1;
                let items = self.items();
                self.slots()
                    .into_iter()
                    .map(|s| match s {
                        Slot::Item(k) => self.item_label(&items[k]),
                        Slot::Prev => format!("Previous ({p}/{pages})"),
                        Slot::Next => format!("Next ({p}/{pages})"),
                        Slot::Row(_) | Slot::Back => "Back".to_string(),
                    })
                    .collect()
            }
        }
    }

    /// A fixed page's item as shown (the hosting line with its riders).
    fn item_label(&self, i: &Item) -> String {
        match (i.kind, self.ride) {
            (ItemKind::RideAgain, _)
                if self.room_list.as_ref().is_some_and(|l| l.again.is_none()) =>
            {
                FIRST_RIDE.to_string()
            }
            (ItemKind::Hosting, RideMode::Hosting { riders }) => format!(
                "Hosting – {riders} rider{}",
                if riders == 1 { "" } else { "s" }
            ),
            _ => i.label.to_string(),
        }
    }

    /// Replaces the current tab page (Settings sub pages) with
    /// the previous / next one.
    fn switch_tab(&mut self, dir: isize) {
        if self.over_workshop() {
            return;
        }
        let Some(Page::Sub(p)) = self.page() else {
            return;
        };
        let p = p.parent().unwrap_or(p);
        let Some(at) = sub::Page::TABS.iter().position(|t| *t == p) else {
            return;
        };
        // The next tab this platform has (the browser has no Riders or
        // Strava page).
        let n = sub::Page::TABS.len() as isize;
        let Some(next) = (1..n)
            .map(|k| sub::Page::TABS[(at as isize + dir * k).rem_euclid(n) as usize])
            .find(|t| t.on(self.platform))
        else {
            return;
        };
        self.stack.pop();
        self.push(Page::Sub(next));
        self.rows.clear();
    }

    fn push(&mut self, page: Page) {
        if matches!(
            page,
            Page::Sub(sub::Page::OpenRooms | sub::Page::PlannedRides)
        ) {
            self.last_card = None;
        }
        // The calendar opens on its day (spec §14 Phase 9 S9a).
        let focus = match page {
            Page::Sub(sub::Page::Calendar(c)) => c.cell_of((c.year, c.month, c.day)).unwrap_or(0),
            Page::Room => self.room_focus,
            _ => page.def().initial_focus,
        };
        self.stack.push(Level {
            page,
            focus,
            scroll: 0,
            over: false,
        });
    }

    /// Replaces the current page with `page` (the calendar's month).
    fn replace_page(&mut self, page: Page) {
        if let Some(l) = self.stack.last_mut() {
            l.page = page;
        }
    }

    /// The calendar's keys (spec §14 Phase 9 S9a): the focus by day and
    /// week, the month and year, the time stepper (`calendar::navigate`);
    /// `None`: the action is the generic one (Confirm on a day, Back, …).
    fn calendar_action(&mut self, c: calendar::Cal, action: Action) -> Option<Effect> {
        use calendar::Nav;
        let minute = self
            .rows
            .get(calendar::TIME)
            .and_then(|r| r.value.as_deref())
            .and_then(|v| {
                let (h, m) = v.split_once(':')?;
                Some(h.parse::<u16>().ok()? * 60 + m.parse::<u16>().ok()?)
            })
            .unwrap_or(0);
        let mut focus = self.focus();
        let nav = match action {
            Action::Left => Nav::Left,
            Action::Right => Nav::Right,
            Action::Up => Nav::Up,
            Action::Down => Nav::Down,
            Action::TabPrev => Nav::Month(-1),
            Action::TabNext => Nav::Month(1),
            Action::Fine(d) if focus == calendar::TIME => Nav::Minutes(i32::from(d)),
            Action::Fine(d) if d < 0 => Nav::Left,
            Action::Fine(_) => Nav::Right,
            Action::Step(i, d) if i == calendar::TIME => {
                focus = i;
                Nav::Minutes(i32::from(d) * calendar::STEP_MIN)
            }
            Action::Step(..) => return Some(Effect::None),
            Action::Confirm | Action::Click(_) => {
                if let Action::Click(i) = action {
                    focus = i;
                }
                match focus {
                    calendar::YEAR_PREV => Nav::Year(-1),
                    calendar::MONTH_PREV => Nav::Month(-1),
                    calendar::MONTH_NEXT => Nav::Month(1),
                    calendar::YEAR_NEXT => Nav::Year(1),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let mut c = c;
        let f = calendar::navigate(&mut c, focus, nav, minute);
        self.replace_page(Page::Sub(sub::Page::Calendar(c)));
        self.set_focus(f);
        Some(Effect::None)
    }

    /// After a `time date …` line from the calendar (a day, Today, a
    /// shortcut): its month shows, the focus on the date.
    fn follow_date(&mut self, effect: &Effect) {
        let Effect::Command(line) = effect else {
            return;
        };
        let Some(d) = calendar::line_date(line) else {
            return;
        };
        if let Some(Page::Sub(sub::Page::Calendar(c))) = self.page() {
            let next = calendar::Cal {
                minute: c.minute,
                ..calendar::Cal::at(d)
            };
            self.replace_page(Page::Sub(sub::Page::Calendar(next)));
            if let Some(f) = next.cell_of((next.year, next.month, next.day)) {
                self.set_focus(f);
            }
        }
    }

    fn close(&mut self) -> Effect {
        if self.stack.is_empty() {
            return Effect::None;
        }
        // The strip goes with its load only: leaving it gives the load up
        // (the app then hides it).
        if self.page() == Some(Page::LoadingRide) {
            return Effect::Command(super::room::CANCEL_LOAD.into());
        }
        // A ride that waits for its trainer is given up the same way.
        if self.page() == Some(Page::WaitTrainer) {
            self.clear();
            return Effect::Command(super::room::TO_ROOM.into());
        }
        let list = self.page() == Some(Page::Room);
        let over = self.over_workshop();
        self.clear();
        if self.room_list.is_some() && !over {
            // The room's list stays: closing a page leads to it, and
            // leaving the list itself opens *More*.
            self.push(Page::Room);
            if list {
                self.set_focus(self.item_count() - 1);
                self.push(Page::RoomMore);
            }
            return Effect::None;
        }
        Effect::Closed
    }

    fn set_focus(&mut self, i: usize) {
        if let Some(l) = self.stack.last_mut() {
            l.focus = i;
        }
    }

    /// Moves the focus one row of the grid up or down (`dy` −1 / +1),
    /// keeping the column; past the last row back to the first (and the
    /// other way), a shorter last row's missing cells go to its last one.
    fn move_grid(&mut self, cols: usize, dy: isize) {
        let n = self.item_count();
        if n == 0 {
            return;
        }
        let rows = n.div_ceil(cols) as isize;
        let (r, c) = ((self.focus() / cols) as isize, self.focus() % cols);
        let r = (r + dy).rem_euclid(rows) as usize;
        self.set_focus((r * cols + c).min(n - 1));
    }

    /// Moves the focus by `step`, wrapping around at both ends.
    fn move_focus(&mut self, step: isize) {
        let n = self.item_count();
        if n == 0 {
            return;
        }
        let f = (self.focus() as isize + step).rem_euclid(n as isize);
        self.set_focus(f as usize);
    }

    /// Shows the previous / next page of a paged list; the focus stays on
    /// the same kind of item (Next stays on Next while there is one).
    fn turn_page(&mut self, dir: isize) -> bool {
        let pages = self.list_pages() as isize;
        let at = self.scroll() as isize;
        let to = at + dir;
        if pages < 2 || !(0..pages).contains(&to) {
            return false;
        }
        let was = self.slots().get(self.focus()).copied();
        if let Some(l) = self.stack.last_mut() {
            l.scroll = to as usize;
        }
        let slots = self.slots();
        let f = was
            .and_then(|w| slots.iter().position(|s| *s == w))
            .or_else(|| {
                slots
                    .iter()
                    .position(|s| matches!(s, Slot::Prev | Slot::Next))
            })
            .unwrap_or(0);
        self.set_focus(f);
        true
    }

    fn ask(&mut self, line: String) -> Effect {
        // A start point or place the rider chose on the page before: the
        // answer they came for is focused. (Any other switch focuses
        // Cancel: a double press does not change the ride by accident.)
        let chosen = [
            super::streamed::OPEN_COMMAND,
            super::places::GO_COMMAND,
            super::rooms::JOIN_COMMAND,
        ]
        .iter()
        .any(|c| line.starts_with(c));
        let e = self.ask_on(Page::ConfirmSwitch, line);
        if chosen {
            self.set_focus(0);
        }
        e
    }

    fn ask_on(&mut self, page: Page, line: String) -> Effect {
        self.pending = Some(line);
        self.push(page);
        Effect::None
    }

    /// Closes the menu and runs `line`.
    fn run_and_close(&mut self, line: String) -> Effect {
        self.close_for(&line);
        Effect::Command(line)
    }

    /// Closes the menu for a line that shows something itself. In the start
    /// room the list stays under it, but not beside the workshop.
    fn close_for(&mut self, line: &str) {
        let over = self.over_workshop();
        self.clear();
        if self.room_list.is_some() && !over && !line.starts_with("workshop") {
            self.push(Page::Room);
        }
    }

    /// Shows a dialog page (the trust dialog, the studio's patch
    /// question) over whatever is open (the menu opens at its top page
    /// first if it was closed).
    fn open_dialog(&mut self, page: Page) -> Effect {
        let opened = !self.is_open();
        if opened {
            self.push(self.base());
        }
        if self.page() != Some(page) {
            self.push(page);
            self.rows.clear();
        }
        if opened { Effect::Opened } else { Effect::None }
    }

    fn select(&mut self, i: usize) -> Effect {
        if let Some(Page::Sub(_)) = self.page() {
            return self.select_row(i);
        }
        let item = match self.slots().get(i).copied() {
            Some(Slot::Item(k)) => self.items().get(k).copied(),
            Some(Slot::Prev) => {
                self.set_focus(i);
                self.turn_page(-1);
                return Effect::None;
            }
            Some(Slot::Next) => {
                self.set_focus(i);
                self.turn_page(1);
                return Effect::None;
            }
            _ => None,
        };
        let Some(item) = item else {
            return Effect::None;
        };
        self.set_focus(i);
        match item.kind {
            ItemKind::Resume => self.close(),
            ItemKind::Open(page) | ItemKind::Dimmed(page) => {
                self.push(page);
                Effect::None
            }
            ItemKind::Hosting => {
                self.push(Page::Sub(sub::Page::RiderList));
                self.rows.clear();
                Effect::None
            }
            ItemKind::Back => self.back(),
            ItemKind::Command { line, close } => {
                if close {
                    self.close_for(line);
                }
                Effect::Command(line.to_owned())
            }
            ItemKind::RunOpen(line, page) => {
                self.push(Page::Sub(page));
                self.rows.clear();
                Effect::Command(line.to_owned())
            }
            ItemKind::RideAgain => {
                let again = self.room_list.as_ref().is_some_and(|l| l.again.is_some());
                let line = if again {
                    super::room::RIDE_AGAIN
                } else {
                    super::room::FIRST_RIDE
                };
                Effect::Command(line.to_owned())
            }
            ItemKind::AgainAlone => self.run_and_close(super::room::AGAIN_ALONE.to_owned()),
            ItemKind::RideAnyway => {
                self.trainer_asked = true;
                self.asked_under = None;
                let Some(line) = self.pending.take() else {
                    return self.back();
                };
                // A join says on its page how it goes.
                let join = line.starts_with("join");
                let effect = self.run_and_close(line);
                if join {
                    self.push(Page::Sub(sub::Page::Join));
                }
                effect
            }
            ItemKind::AskEvent(line) => self.ask_on(Page::ConfirmEvent, line.to_owned()),
            ItemKind::RunPending => match self.pending.take() {
                Some(line) => self.run_and_close(line),
                None => self.back(),
            },
            ItemKind::EndRide(to) => {
                if super::room::others(self.ride) > 0 {
                    self.ask_on(Page::ConfirmEndHosted, to.line().to_owned())
                } else {
                    self.run_and_close(to.line().to_owned())
                }
            }
            ItemKind::RunPendingBack => {
                let line = self.pending.take();
                self.back();
                line.map_or(Effect::None, Effect::Command)
            }
            ItemKind::RunPendingLeaveRide => {
                let line = self.pending.take();
                self.back();
                // The ride's own pages (its page, its file page) go too; a
                // deleted region's page (spec 4.7.4 R-2).
                while matches!(
                    self.page(),
                    Some(Page::Sub(
                        sub::Page::HistoryRide(_)
                            | sub::Page::HistoryRideFile(_)
                            | sub::Page::HistoryClimbs(_)
                            | sub::Page::RegionDownload(_)
                    ))
                ) && self.stack.len() > 1
                {
                    self.stack.pop();
                }
                self.rows.clear();
                line.map_or(Effect::None, Effect::Command)
            }
        }
    }

    fn select_row(&mut self, i: usize) -> Effect {
        let Some(slot) = self.slots().get(i).copied() else {
            return Effect::None;
        };
        self.set_focus(i);
        let row = match slot {
            Slot::Back => return self.back(),
            Slot::Prev => {
                self.turn_page(-1);
                return Effect::None;
            }
            Slot::Next => {
                self.turn_page(1);
                return Effect::None;
            }
            Slot::Row(r) => r,
            // (Only fixed pages have items.)
            Slot::Item(_) => return Effect::None,
        };
        match self.rows[row].confirm.clone() {
            Some(Activate::Command(line)) => Effect::Command(line),
            Some(Activate::Ask(line)) => self.ask(line),
            Some(Activate::AskForget(line)) => self.ask_on(Page::ConfirmForget, line),
            Some(Activate::AskDelete(line)) => self.ask_on(Page::ConfirmDelete, line),
            Some(Activate::AskRegionDelete(line)) => self.ask_on(Page::ConfirmRegionDelete, line),
            Some(Activate::AskRegionCancel(line)) => self.ask_on(Page::ConfirmRegionCancel, line),
            Some(Activate::Run(line)) => self.run_and_close(line),
            Some(Activate::CommandBack(line)) => {
                self.stack.pop();
                self.rows.clear();
                Effect::Command(line)
            }
            Some(Activate::CommandBackTwo(line)) => {
                self.stack.pop();
                if self.stack.len() > 1 {
                    self.stack.pop();
                }
                self.rows.clear();
                Effect::Command(line)
            }
            Some(Activate::Open(p)) => {
                self.push(Page::Sub(p));
                self.rows.clear();
                Effect::None
            }
            Some(Activate::RunOpen(line, p)) => {
                self.push(Page::Sub(p));
                self.rows.clear();
                Effect::Command(line)
            }
            Some(Activate::Disabled) | None => Effect::None,
        }
    }

    /// Left / right on a value row: its command line; on another row of a
    /// paged list: the previous / next page.
    fn change(&mut self, right: bool) -> Effect {
        let row = match self.slots().get(self.focus()) {
            Some(Slot::Row(r)) => self.rows.get(*r),
            _ => None,
        };
        match row.and_then(|row| if right { &row.right } else { &row.left }.clone()) {
            Some(line) => Effect::Command(line),
            None => {
                self.turn_page(if right { 1 } else { -1 });
                Effect::None
            }
        }
    }

    /// Applies one action, with the rows of the [`Page::Sub`] pages from
    /// `rows` (read again before and after the action, so they show the
    /// current values).
    pub fn apply_with(&mut self, action: Action, rows: impl Fn(sub::Page) -> Vec<Row>) -> Effect {
        self.refresh(&rows);
        let effect = self.apply(action);
        self.refresh(&rows);
        effect
    }

    /// Reads the current page's rows again. A rider editor whose rider is
    /// gone (deleted), or a world that is no longer listed, goes back to
    /// the list.
    pub fn refresh(&mut self, rows: &impl Fn(sub::Page) -> Vec<Row>) {
        match self.page() {
            Some(Page::Sub(p)) => {
                if matches!(
                    p,
                    sub::Page::OpenRooms | sub::Page::PlannedRides | sub::Page::PlannedDay(_)
                ) {
                    self.refresh_server_list(p, rows(p));
                    return;
                }
                if matches!(
                    p,
                    sub::Page::OpenRoom(_) | sub::Page::PlannedRide(_) | sub::Page::PlannedDays
                ) {
                    self.last_card = Some(p);
                }
                let ride = super::rooms::focus_row;
                let had = ride(&self.rows);
                self.rows = rows(p);
                // A start point picked on the globe: its row is new, above
                // the page's others. It takes the focus (on the list's
                // page it is on), so Enter / A rides from there and never
                // lands on a row that only says something.
                if p == sub::Page::Worlds
                    && had.is_none()
                    && let Some(i) = ride(&self.rows)
                {
                    self.focus_on_row(i);
                }
                if matches!(
                    p,
                    sub::Page::Rider(_)
                        | sub::Page::World(_)
                        | sub::Page::WorldRoutes(_)
                        | sub::Page::WorldParts(_)
                        | sub::Page::WorldSource(_)
                        | sub::Page::HistoryRide(_)
                        | sub::Page::HistoryClimbs(_)
                        | sub::Page::HistoryRideFile(_)
                        | sub::Page::BindGroup(_)
                        | sub::Page::TrustedKey(_)
                        | sub::Page::Device(_)
                        | sub::Page::RegionLevel(_)
                        | sub::Page::RegionDownload(_)
                ) && self.rows.is_empty()
                {
                    self.stack.pop();
                    self.refresh(rows);
                    return;
                }
                let pages = self.list_pages();
                if let Some(l) = self.stack.last_mut() {
                    l.scroll = l.scroll.min(pages - 1);
                }
                let n = self.item_count();
                if self.focus() >= n {
                    self.set_focus(n - 1);
                }
            }
            _ => self.rows.clear(),
        }
    }

    /// Focuses row `i` of a [`Page::Sub`] page, on the list's page it is on.
    fn focus_on_row(&mut self, i: usize) {
        let per = match self.list_pages() {
            1 => usize::MAX,
            _ => self.page_rows(),
        };
        if let Some(l) = self.stack.last_mut() {
            l.scroll = i / per;
        }
        self.set_focus(i % per);
    }

    /// The rows of *Open rooms* and *Planned rides* (spec 3.2.8 stages 5 and
    /// 7), which change under the rider's hand: the focus stays on its room
    /// wherever that is now, on *Next* or *Back* on those. The room is gone:
    /// on the row in its place. The first rooms to come take it from the
    /// first row.
    fn refresh_server_list(&mut self, page: sub::Page, rows: Vec<Row>) {
        let is_room = |r: &Row| {
            matches!(
                r.confirm,
                Some(Activate::Open(
                    sub::Page::OpenRoom(_) | sub::Page::PlannedRide(_)
                ))
            )
        };
        let was = self.slots().get(self.focus()).copied();
        let first = self.focus() == 0 && self.scroll() == 0;
        let old = std::mem::replace(&mut self.rows, rows);
        let at = |c: &Option<Activate>| self.rows.iter().position(|r| r.confirm == *c);
        let row = match was {
            _ if old.is_empty() => {
                // (Before the rides may stand *Choose a day*.)
                let ride = first && page == sub::Page::PlannedRides;
                self.last_card
                    .and_then(|c| at(&Some(Activate::Open(c))))
                    .or_else(|| ride.then(|| self.rows.iter().position(is_room)).flatten())
            }
            Some(Slot::Row(_)) if first && !old.iter().any(is_room) => {
                self.rows.iter().position(is_room)
            }
            Some(Slot::Row(i)) => old.get(i).and_then(|r| at(&r.confirm)),
            _ => None,
        };
        if let Some(i) = row {
            self.focus_on_row(i);
        }
        let pages = self.list_pages();
        if let Some(l) = self.stack.last_mut() {
            l.scroll = l.scroll.min(pages - 1);
        }
        let slots = self.slots();
        match was {
            Some(w @ (Slot::Prev | Slot::Next | Slot::Back)) if !old.is_empty() => {
                let i = slots.iter().position(|s| *s == w);
                self.set_focus(i.unwrap_or(slots.len() - 1));
            }
            _ => self.set_focus(self.focus().min(slots.len() - 1)),
        }
    }

    /// The menu as Back would show it: what lies under the current page.
    pub fn under(&self, rows: &impl Fn(sub::Page) -> Vec<Row>) -> Option<Self> {
        if self.stack.len() < 2 {
            return None;
        }
        let mut m = self.clone();
        m.stack.pop();
        m.rows.clear();
        m.refresh(rows);
        Some(m)
    }

    fn back(&mut self) -> Effect {
        if self.stack.len() > 1 {
            if matches!(
                self.page(),
                Some(
                    Page::ConfirmSwitch
                        | Page::JoinOpened
                        | Page::ConfirmEndHosted
                        | Page::ConfirmEvent
                        | Page::ConfirmForget
                        | Page::ConfirmDelete
                        | Page::ConfirmRegionDelete
                        | Page::ConfirmRegionCancel
                )
            ) {
                self.pending = None;
            }
            // The page the ride was chosen on asks again itself.
            if self.page() == Some(Page::NoTrainer) {
                self.pending = self.asked_under.take();
            }
            self.stack.pop();
            self.rows.clear();
            Effect::None
        } else {
            self.close()
        }
    }

    /// Applies one action. A command item that closes the menu reports
    /// only its command; check [`Self::is_open`] for the close.
    pub fn apply(&mut self, action: Action) -> Effect {
        if self.is_open()
            && let Some(Page::Sub(sub::Page::Calendar(c))) = self.page()
            && let Some(effect) = self.calendar_action(c, action)
        {
            return effect;
        }
        // (Pressed in the workshop: the list comes under its question.)
        if matches!(action, Action::JoinPlanned(_)) && self.room_list.is_some() && !self.is_open() {
            self.push(Page::Room);
        }
        let before = self.room_list.is_some().then(|| self.clone());
        let effect = self.apply_generic(action);
        self.follow_date(&effect);
        if let Some(before) = before
            && let Effect::Command(line) = &effect
            && super::room::starts_ride(line)
        {
            return self.ride_from_room(before, line.clone());
        }
        effect
    }

    /// A ride chosen in the start room: without a trainer it asks once
    /// first, over the page it was chosen on (`before` the choice).
    fn ride_from_room(&mut self, before: Self, line: String) -> Effect {
        let again = line == super::room::RIDE_AGAIN;
        let room = [
            super::rooms::JOIN_COMMAND,
            super::planned::JOIN_RIDE_COMMAND,
        ]
        .contains(&line.split_whitespace().next().unwrap_or_default());
        (self.again_ran, self.room_ran) = (again, room);
        let missing = |l: &RoomList| l.trainer == TrainerNow::Missing;
        if self.trainer_asked || !self.room_list.as_ref().is_some_and(missing) {
            return Effect::Command(line);
        }
        *self = before;
        (self.again_ran, self.room_ran) = (again, room);
        self.asked_under = self.pending.take();
        self.ask_on(Page::NoTrainer, line)
    }

    fn apply_generic(&mut self, action: Action) -> Effect {
        if action == Action::RiderPage {
            // (The browser app's riders have no profiles: the one who rides.)
            let list = sub::Page::Riders;
            let page = if self.has(list) {
                list
            } else {
                sub::Page::OwnRider
            };
            return self.apply_generic(Action::OpenSub(page));
        }
        if action == Action::TrustDialog {
            return self.open_dialog(Page::ConfirmTrust);
        }
        if action == Action::PatchDialog {
            return self.open_dialog(Page::ConfirmPatch);
        }
        if let Action::AskEndHosted(to) = action {
            let e = self.open_dialog(Page::ConfirmEndHosted);
            self.pending = Some(to.line().to_owned());
            return e;
        }
        if let Action::JoinPlanned(key) = action {
            let line = format!("{} {key}", super::planned::JOIN_RIDE_COMMAND);
            if self.room_list.is_some() {
                return self.run_and_close(line);
            }
            // (A question that waits is answered with no.)
            while self.is_open() && self.pending.is_some() && self.page() != Some(Page::JoinOpened)
            {
                self.back();
            }
            let e = self.open_dialog(Page::JoinOpened);
            self.pending = Some(line);
            return e;
        }
        if let Action::Show(p) = action {
            if self.page() == Some(p) {
                return Effect::None;
            }
            let opened = !self.is_open();
            self.clear();
            self.push(p);
            return if opened { Effect::Opened } else { Effect::None };
        }
        if let Action::Hide(p) = action {
            if self.page() != Some(p) {
                return Effect::None;
            }
            self.clear();
            if self.room_list.is_some() {
                self.push(Page::Room);
                return Effect::None;
            }
            return Effect::Closed;
        }
        if let Action::OverWorkshop(p) = action {
            let opened = !self.is_open();
            self.clear();
            self.push(Page::Sub(p));
            if let Some(l) = self.stack.first_mut() {
                l.over = true;
            }
            return if opened { Effect::Opened } else { Effect::None };
        }
        if let Action::OpenSub(p) = action {
            // Not a page this platform lacks (`menu strava` in the
            // browser).
            if !self.has(p) {
                return Effect::None;
            }
            let opened = !self.is_open();
            self.clear();
            self.push(self.base());
            // The place's card stands under its list, also from a point
            // pressed on the globe, and a day of the calendar under its
            // rides: *Back* leads there.
            if super::where_to_ride::is_page(p) || super::planned::is_page(p) {
                let above = std::iter::successors(p.parent(), |q| q.parent());
                let above: Vec<_> = above.collect();
                for q in above.into_iter().rev() {
                    self.push(Page::Sub(q));
                }
            }
            self.push(Page::Sub(p));
            return if opened { Effect::Opened } else { Effect::None };
        }
        if !self.is_open() {
            return match action {
                Action::Open => {
                    self.push(self.base());
                    Effect::Opened
                }
                _ => Effect::None,
            };
        }
        match action {
            Action::Open
            | Action::RiderPage
            | Action::TrustDialog
            | Action::PatchDialog
            | Action::Show(_)
            | Action::Hide(_)
            | Action::AskEndHosted(_)
            | Action::JoinPlanned(_)
            | Action::OverWorkshop(_)
            | Action::OpenSub(_) => Effect::None,
            Action::Fine(d) => self.apply_generic(if d < 0 { Action::Left } else { Action::Right }),
            // A grid: the arrows move the focus in two directions.
            Action::Left | Action::Right if self.grid_columns().is_some() => {
                self.move_focus(if action == Action::Right { 1 } else { -1 });
                Effect::None
            }
            Action::Up | Action::Down if self.grid_columns().is_some() => {
                let cols = self.grid_columns().expect("a grid");
                self.move_grid(cols, if action == Action::Down { 1 } else { -1 });
                Effect::None
            }
            Action::Left | Action::Right => {
                if matches!(self.page(), Some(Page::Sub(_))) {
                    self.change(action == Action::Right)
                } else {
                    // A fixed page paged in touch mode (spec 3.2.2).
                    self.turn_page(if action == Action::Right { 1 } else { -1 });
                    Effect::None
                }
            }
            Action::TabPrev | Action::TabNext => {
                self.switch_tab(if action == Action::TabNext { 1 } else { -1 });
                Effect::None
            }
            Action::Close => self.close(),
            Action::Up => {
                self.move_focus(-1);
                Effect::None
            }
            Action::Down => {
                self.move_focus(1);
                Effect::None
            }
            Action::Confirm => self.select(self.focus()),
            Action::Back => self.back(),
            Action::Hover(i) => {
                if i < self.item_count() {
                    self.set_focus(i);
                }
                Effect::None
            }
            Action::Click(i) => self.select(i),
            Action::Step(i, dir) => {
                if i >= self.item_count() || self.grid_columns().is_some() {
                    return Effect::None;
                }
                self.set_focus(i);
                match self.page() {
                    Some(Page::Sub(_)) => self.change(dir > 0),
                    _ => Effect::None,
                }
            }
        }
    }
}

/// "Label:  < value >" for a value row, "Label:  value" for a shown value.
pub fn row_label(r: &Row) -> String {
    match &r.value {
        Some(v) if r.left.is_some() || r.right.is_some() => format!("{}:  < {v} >", r.label),
        Some(v) => format!("{}:  {v}", r.label),
        None => r.label.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(m: &Menu) -> Vec<&'static str> {
        m.items().iter().map(|i| i.label).collect()
    }

    /// The workshop app's menu (spec 14 Phase 4, 4Q): its top page has
    /// the workshop, the dressing room, the riders and the settings – no
    /// ride, world or navi; its Settings no trainer or audio.
    #[test]
    fn the_workshop_app_has_its_own_top_and_settings_pages() {
        let mut m = Menu::for_platform(Platform::Browser);
        m.set_workshop_app(true);
        m.apply(Action::Open);
        assert_eq!(
            labels(&m),
            ["Workshop", "Dressing room", "Riders", "Settings"]
        );
        assert_eq!(
            m.apply(Action::Confirm),
            Effect::Command("workshop open".into())
        );
        m.apply(Action::Open);
        m.apply(Action::Click(3));
        assert_eq!(m.page(), Some(Page::Settings));
        assert_eq!(
            labels(&m),
            ["Account", "Controls, input mapping", "Display", "Back"]
        );
    }

    /// The menu of the start room with its list open.
    fn in_the_room(trainer: TrainerNow) -> Menu {
        let mut m = Menu::default();
        m.set_room_list(Some(RoomList {
            rider: "Ada Rider".into(),
            trainer,
            public: true,
            rooms: String::new(),
            planned: String::new(),
            again: None,
        }));
        m.apply(Action::Open);
        assert_eq!(m.page(), Some(Page::Room));
        m
    }

    fn click(m: &mut Menu, label: &str) -> Effect {
        let labels = m.labels();
        let i = labels
            .iter()
            .position(|l| l == label)
            .unwrap_or_else(|| panic!("no {label} in {labels:?}"));
        m.apply(Action::Click(i))
    }

    /// The start room's list (spec 3.2.8): seven rows with and without a
    /// trainer; what each leads to; Back opens *More*.
    #[test]
    fn the_rooms_list_has_seven_rows_and_no_dead_end() {
        let mut m = in_the_room(TrainerNow::TestRider);
        assert_eq!(
            m.labels(),
            [
                "First ride",
                "Where to ride",
                "Open rooms",
                "Planned rides",
                "Workshop",
                "Trainer & sensors",
                "More"
            ]
        );
        for (row, page) in [
            ("Where to ride", Page::Sub(sub::Page::Worlds)),
            ("Open rooms", Page::Sub(sub::Page::OpenRooms)),
            ("Planned rides", Page::Sub(sub::Page::PlannedRides)),
            ("Trainer & sensors", Page::Sub(sub::Page::Devices)),
            ("More", Page::RoomMore),
        ] {
            click(&mut m, row);
            assert_eq!(m.page(), Some(page), "{row}");
            assert!(m.on_a_page());
            m.apply(Action::Back);
            assert_eq!(m.page(), Some(Page::Room));
            assert!(!m.on_a_page());
        }
        // Esc, B, the right button: *More*, and back.
        m.apply(Action::Back);
        assert_eq!(m.page(), Some(Page::RoomMore));
        m.apply(Action::Back);
        assert_eq!(m.page(), Some(Page::Room));
        // The workshop has the room: no list beside it.
        assert_eq!(
            click(&mut m, "Workshop"),
            Effect::Command("workshop open".into())
        );
        assert!(!m.is_open());
        m.apply(Action::Show(Page::Room));
        assert_eq!(m.focused_row(), Some(RoomRow::Workshop), "back on its row");
        // Closing from deep inside leads to the list, not out of the room.
        let mut m = in_the_room(TrainerNow::TestRider);
        click(&mut m, "More");
        click(&mut m, "Settings");
        m.apply(Action::Close);
        assert_eq!((m.page(), m.depth()), (Some(Page::Room), 1));
        // Into a ride: the list goes with the room.
        m.set_room_list(None);
        assert!(!m.is_open());
        m.apply(Action::Open);
        assert_eq!(m.page(), Some(Page::Top));
    }

    fn room(id: u32) -> Row {
        sub::open_row("Ride", None, sub::Page::OpenRoom(id))
    }

    /// The rows of *Open rooms* with these rooms, and the menu on them.
    fn open_rooms(m: &mut Menu, ids: &[u32]) {
        let rows: Vec<Row> = ids
            .iter()
            .map(|i| room(*i))
            .chain([sub::open_row("Join with a link", None, sub::Page::Join)])
            .collect();
        m.refresh(&|p| match p {
            sub::Page::OpenRooms => rows.clone(),
            _ => Vec::new(),
        });
    }

    /// The room with the focus, over the list's pages.
    fn focused_room(m: &Menu) -> Option<u32> {
        let row = (*m.shown_rows().get(m.focus())?)?;
        match m.all_rows()[row].confirm {
            Some(Activate::Open(sub::Page::OpenRoom(k))) => Some(k),
            _ => None,
        }
    }

    /// The list of rooms changes under the rider's hand (spec 3.2.8): the
    /// focus stays on its room, over the pages of a long list too; the row
    /// it is on closes: the next one has it.
    #[test]
    fn the_focus_stays_on_its_room_when_the_list_changes() {
        let mut m = in_the_room(TrainerNow::TestRider);
        m.apply(Action::OpenSub(sub::Page::OpenRooms));
        // Nothing there yet; then the first answer.
        open_rooms(&mut m, &[]);
        assert_eq!(focused_room(&m), None);
        open_rooms(&mut m, &[1, 2, 3]);
        assert_eq!(focused_room(&m), Some(1), "the first room");
        m.apply(Action::Down);
        open_rooms(&mut m, &[3, 1, 2]);
        assert_eq!(focused_room(&m), Some(2));
        // To the second page of a long list, and back.
        open_rooms(&mut m, &[10, 11, 12, 13, 14, 15, 16, 17, 2, 1]);
        assert_eq!(focused_room(&m), Some(2));
        assert_eq!(m.labels()[0], "Ride");
        open_rooms(&mut m, &[2, 1]);
        assert_eq!(focused_room(&m), Some(2));
        // It closes.
        open_rooms(&mut m, &[4, 1]);
        assert_eq!(focused_room(&m), Some(4));
        // *Back* stays *Back*.
        m.apply(Action::Up);
        open_rooms(&mut m, &[1, 2, 3, 4]);
        assert_eq!(m.labels()[m.focus()], "Back");
    }

    /// Back from a room's card leads to its row, wherever that is now; and
    /// the list drawn beside the card has it focused.
    #[test]
    fn back_from_a_card_leads_to_its_row() {
        let mut m = in_the_room(TrainerNow::TestRider);
        m.apply(Action::OpenSub(sub::Page::OpenRooms));
        open_rooms(&mut m, &[1, 2, 3]);
        m.apply(Action::Click(1));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::OpenRoom(2))));
        open_rooms(&mut m, &[]);
        let now = |p| match p {
            sub::Page::OpenRooms => vec![room(3), room(1), room(2)],
            _ => Vec::new(),
        };
        let list = m.under(&now).expect("the list");
        assert_eq!((focused_room(&list), list.focus()), (Some(2), 2));
        m.apply(Action::Back);
        m.refresh(&now);
        assert_eq!((focused_room(&m), m.focus()), (Some(2), 2));
        // Once more from the room's list: from the top again.
        m.apply(Action::Back);
        m.apply(Action::OpenSub(sub::Page::OpenRooms));
        m.refresh(&now);
        assert_eq!(focused_room(&m), Some(3));
    }

    /// The trainer comes and goes: its row moves, the focus stays on its row.
    #[test]
    fn the_focus_stays_on_its_row_when_the_trainer_comes() {
        let mut m = in_the_room(TrainerNow::Missing);
        assert_eq!(m.labels()[0], "Connect your trainer");
        assert_eq!(m.item_count(), 7);
        assert_eq!(m.focused_row(), Some(RoomRow::Connect));
        let mut l = m.room_list().unwrap().clone();
        l.trainer = TrainerNow::Connected("Made-up Trainer".into());
        m.set_room_list(Some(l.clone()));
        assert_eq!(m.focused_row(), Some(RoomRow::Trainer));
        m.apply(Action::Click(2));
        m.apply(Action::Back);
        assert_eq!(m.focused_row(), Some(RoomRow::Rooms));
        l.trainer = TrainerNow::Missing;
        m.set_room_list(Some(l));
        assert_eq!(m.focused_row(), Some(RoomRow::Rooms));
    }

    /// Without a trainer a ride asks once per start, wherever it was chosen.
    #[test]
    fn a_ride_without_a_trainer_is_asked_about_once() {
        let mut m = in_the_room(TrainerNow::Missing);
        assert_eq!(click(&mut m, FIRST_RIDE), Effect::None);
        assert_eq!(m.page(), Some(Page::NoTrainer));
        assert_eq!(
            m.labels(),
            ["Connect trainer", "Ride with the test rider", "Cancel"]
        );
        // *Cancel* is not an answer: the next ride asks again.
        click(&mut m, "Cancel");
        assert_eq!(m.page(), Some(Page::Room));
        let page = Page::Sub(sub::Page::OpenRoom(7));
        let join = Row {
            confirm: Some(Activate::Run("room.join tuesday".into())),
            ..Row::action("Join", "")
        };
        let rows = |p| match p {
            sub::Page::OpenRoom(_) => vec![join.clone()],
            _ => Vec::new(),
        };
        m.apply_with(Action::OpenSub(sub::Page::OpenRoom(7)), rows);
        assert_eq!(m.apply_with(Action::Confirm, rows), Effect::None);
        assert_eq!(m.page(), Some(Page::NoTrainer));
        // *Cancel* there leads back to the room's card.
        m.apply_with(Action::Back, rows);
        assert_eq!(m.page(), Some(page));
        m.apply_with(Action::Confirm, rows);
        assert_eq!(
            click(&mut m, "Ride with the test rider"),
            Effect::Command("room.join tuesday".into())
        );
        assert_eq!(m.page(), Some(Page::Room));
        // It does not take the rider: the way to the other rooms.
        m.apply(Action::Show(Page::NotStarted));
        assert_eq!(m.labels(), ["Open rooms", "Close"]);
        m.apply(Action::Close);
        assert_eq!(
            click(&mut m, FIRST_RIDE),
            Effect::Command(crate::menu::room::FIRST_RIDE.into())
        );
        // With a trainer nothing is asked.
        let mut m = in_the_room(TrainerNow::Connecting("Made-up Trainer".into()));
        assert!(matches!(click(&mut m, FIRST_RIDE), Effect::Command(_)));
        // *Connect trainer* searches at once.
        let mut m = in_the_room(TrainerNow::Missing);
        click(&mut m, FIRST_RIDE);
        assert_eq!(
            click(&mut m, "Connect trainer"),
            Effect::Command("devices.scan".into())
        );
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::DeviceSearch)));
    }

    #[test]
    fn opens_at_the_top_page_with_resume_focused() {
        let mut m = Menu::default();
        assert!(!m.is_open());
        // Closed: only Open does anything.
        for a in [Action::Confirm, Action::Back, Action::Down, Action::Close] {
            assert_eq!(m.apply(a), Effect::None);
            assert!(!m.is_open());
        }
        assert_eq!(m.apply(Action::Open), Effect::Opened);
        assert_eq!(m.page(), Some(Page::Top));
        assert_eq!(
            labels(&m),
            [
                "Resume", "Ride", "World", "Workshop", "Navi", "Settings", "Quit"
            ]
        );
        assert_eq!(m.focus(), 0);
        // Open again while open: nothing.
        assert_eq!(m.apply(Action::Open), Effect::None);
        assert_eq!(m.apply(Action::Confirm), Effect::Closed);
        assert!(!m.is_open());
    }

    #[test]
    fn focus_moves_and_wraps() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Down);
        m.apply(Action::Down);
        assert_eq!(m.focus(), 2);
        m.apply(Action::Up);
        assert_eq!(m.focus(), 1);
        m.apply(Action::Up);
        m.apply(Action::Up);
        assert_eq!(m.focus(), 6, "wraps to Quit");
        m.apply(Action::Down);
        assert_eq!(m.focus(), 0, "wraps to Resume");
        // Left / right: no value rows yet.
        m.apply(Action::Right);
        assert_eq!((m.page(), m.focus()), (Some(Page::Top), 0));
        // Hover focuses, out of range is ignored.
        m.apply(Action::Hover(4));
        assert_eq!(m.focus(), 4);
        m.apply(Action::Hover(40));
        assert_eq!(m.focus(), 4);
    }

    #[test]
    fn page_stack_back_and_back_at_the_top_closes() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Hover(5));
        assert_eq!(m.apply(Action::Confirm), Effect::None);
        assert_eq!(m.page(), Some(Page::Settings));
        assert_eq!(m.depth(), 2);
        // Back returns to the top page with the focus where it was.
        assert_eq!(m.apply(Action::Back), Effect::None);
        assert_eq!((m.page(), m.focus()), (Some(Page::Top), 5));
        // The Back item of a page goes up too.
        m.apply(Action::Click(1));
        assert_eq!(m.page(), Some(Page::Ride));
        assert_eq!(
            labels(&m)[3..],
            ["Host a ride", "Strava recording", "Restart", "Back"]
        );
        m.apply(Action::Click(6));
        assert_eq!((m.page(), m.focus()), (Some(Page::Top), 1));
        // World: its own page (rows from the ride catalog).
        m.apply(Action::Click(2));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::WorldHome)));
        m.apply(Action::Back);
        // Back at the top closes.
        assert_eq!(m.apply(Action::Back), Effect::Closed);
        assert!(!m.is_open());
        // Close from a sub page closes everything; reopening starts at the top.
        m.apply(Action::Open);
        m.apply(Action::Click(4));
        assert_eq!(m.page(), Some(Page::Navi));
        assert_eq!(
            labels(&m),
            [
                "Routes",
                "Rides",
                "Training history",
                "GPX import",
                "Strava",
                "Riders in this ride",
                "Back"
            ]
        );
        assert_eq!(m.apply(Action::Close), Effect::Closed);
        m.apply(Action::Open);
        assert_eq!((m.page(), m.focus(), m.depth()), (Some(Page::Top), 0, 1));
    }

    #[test]
    fn restart_and_quit_ask_first_with_cancel_focused() {
        // Restart: on the Ride page.
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(5));
        assert_eq!(m.page(), Some(Page::ConfirmRestart));
        assert_eq!(labels(&m)[m.focus()], "Cancel");
        // Confirming Cancel goes back, nothing is run.
        assert_eq!(m.apply(Action::Confirm), Effect::None);
        assert_eq!(m.page(), Some(Page::Ride));
        m.apply(Action::Click(5));
        m.apply(Action::Up);
        assert_eq!(m.apply(Action::Confirm), Effect::Command("reset".into()));
        // Quit.
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(6));
        assert_eq!(m.page(), Some(Page::ConfirmQuit));
        assert_eq!(m.apply(Action::Back), Effect::None);
        m.apply(Action::Click(6));
        assert_eq!(m.apply(Action::Click(0)), Effect::Command("quit".into()));
    }

    use crate::riders::{Rider, Riders};
    use crate::settings::Settings;

    /// *End ride* (spec 3.2.8): the top page's last row where the ride can
    /// end in the start room, *Quit* elsewhere; Cancel is focused, both
    /// rows run their line and close the menu.
    #[test]
    fn end_ride_takes_quits_place_where_the_room_is() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        assert_eq!(m.labels().last().unwrap(), "Quit");
        m.set_ends_in_room(true);
        assert_eq!(m.labels().len(), 7);
        assert_eq!(m.labels().last().unwrap(), "End ride");
        m.apply(Action::Click(6));
        assert_eq!(m.page(), Some(Page::EndRide));
        assert_eq!(m.labels(), ["Back to the room", "Quit the app", "Cancel"]);
        assert_eq!(m.labels()[m.focus()], "Cancel");
        let mut back = m.clone();
        back.apply(Action::Confirm);
        assert_eq!(back.page(), Some(Page::Top));
        let mut quit = m.clone();
        assert_eq!(
            quit.apply(Action::Click(1)),
            Effect::Command("ride.end quit --yes".into())
        );
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("ride.end room --yes".into())
        );
        assert!(!m.is_open());
    }

    /// A host with riders is asked first, from *End ride*, the end card
    /// and the console; nobody joined: no second question.
    #[test]
    fn a_hosted_ride_asks_before_it_ends() {
        let at = |riders| {
            let mut m = Menu::default();
            m.set_ends_in_room(true);
            m.set_ride_mode(RideMode::Hosting { riders });
            m.apply(Action::Open);
            m.apply(Action::Click(6));
            m
        };
        let mut m = at(4);
        assert_eq!(m.apply(Action::Click(0)), Effect::None);
        assert_eq!(m.page(), Some(Page::ConfirmEndHosted));
        assert_eq!(m.labels(), ["End it for everyone", "Cancel"]);
        assert_eq!(m.focus(), 1);
        let mut no = m.clone();
        no.apply(Action::Confirm);
        assert_eq!((no.page(), no.pending()), (Some(Page::EndRide), None));
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("ride.end room --yes".into())
        );
        assert!(!m.is_open());
        assert_eq!(
            at(1).apply(Action::Click(0)),
            Effect::Command("ride.end room --yes".into()),
            "alone on the own server"
        );
        // The console's `ride.end quit`.
        let mut m = Menu::default();
        m.set_ride_mode(RideMode::Hosting { riders: 2 });
        assert_eq!(m.apply(Action::AskEndHosted(EndTo::Quit)), Effect::Opened);
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("ride.end quit --yes".into())
        );
    }

    /// The app's own pages stand alone: the strip is left only by giving
    /// the load up, the end card by riding on.
    #[test]
    fn the_strip_and_the_end_card_stand_alone() {
        let mut m = Menu::default();
        assert_eq!(m.apply(Action::Show(Page::LoadingRide)), Effect::Opened);
        assert_eq!((m.depth(), m.labels()), (1, vec!["Cancel".to_owned()]));
        for a in [
            Action::Confirm,
            Action::Back,
            Action::Close,
            Action::Click(0),
        ] {
            assert_eq!(m.apply(a), Effect::Command("ride.cancel".into()), "{a:?}");
            assert!(m.is_open(), "until the load is gone");
        }
        assert_eq!(m.apply(Action::Hide(Page::NotStarted)), Effect::None);
        assert_eq!(m.apply(Action::Hide(Page::LoadingRide)), Effect::Closed);
        assert!(!m.is_open());
        m.apply(Action::Show(Page::RideEnded));
        assert_eq!(m.labels(), ["Back to the room", "Ride again", "Ride on"]);
        let mut again = m.clone();
        assert_eq!(
            again.apply(Action::Click(1)),
            Effect::Command("ride.restart".into())
        );
        assert!(!again.is_open());
        assert_eq!(m.apply(Action::Back), Effect::Closed);
    }

    fn riders() -> Riders {
        let mut r = Riders::default();
        for (name, kg) in [("Alex", 78.0), ("Anna", 61.0)] {
            r.add(Rider {
                name: name.into(),
                weight_kg: kg,
                // Saved before 2026-12-01 without a bike: the road bike.
                bike: None,
                ..Rider::default()
            })
            .unwrap();
        }
        r
    }

    /// Applies `a` with the rows of the given settings and riders.
    fn act(m: &mut Menu, a: Action, s: &Settings, r: &Riders) -> Effect {
        m.apply_with(a, |p| sub::rows(p, s, r))
    }

    #[test]
    fn ride_page_starts_events_and_closes() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        assert_eq!(m.page(), Some(Page::Ride));
        assert_eq!(
            labels(&m),
            [
                "Events",
                "Workouts",
                "Join a ride",
                "Host a ride",
                "Strava recording",
                "Restart",
                "Back"
            ]
        );
        // The Strava recording: the same as S (spec §2.8.1), the menu closes.
        assert_eq!(
            m.apply(Action::Click(4)),
            Effect::Command("strava.record".into())
        );
        assert!(!m.is_open());
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(0));
        assert_eq!(m.page(), Some(Page::Events));
        assert_eq!(
            labels(&m),
            [
                "Race: 1 lap / 5 km, 5 bots",
                "Group ride at 150 W",
                "Time trial vs your ghost",
                "End the event",
                "Back"
            ]
        );
        // An event start asks first, with Cancel focused.
        assert_eq!(m.apply(Action::Confirm), Effect::None);
        assert_eq!(m.page(), Some(Page::ConfirmEvent));
        assert_eq!(m.labels(), ["Start now", "Organiser rules", "Cancel"]);
        assert_eq!(m.focus(), 2);
        assert_eq!(m.pending(), Some("event race --bots 5"));
        // The organiser's rules (K6) and back: the question stays.
        m.apply(Action::Click(1));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::EventRules)));
        m.apply(Action::Back);
        assert_eq!(m.page(), Some(Page::ConfirmEvent));
        assert_eq!(m.pending(), Some("event race --bots 5"));
        m.apply(Action::Click(2));
        assert_eq!(m.page(), Some(Page::Events));
        m.apply(Action::Click(0));
        assert_eq!(m.page(), Some(Page::ConfirmEvent));
        m.set_focus(2);
        // Cancel: back on the Events page, nothing run.
        assert_eq!(m.apply(Action::Confirm), Effect::None);
        assert_eq!((m.page(), m.focus()), (Some(Page::Events), 0));
        assert_eq!(m.pending(), None);
        // Start now: runs the line and closes for the countdown.
        m.apply(Action::Confirm);
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("event race --bots 5".into())
        );
        assert!(!m.is_open(), "closes for the countdown");
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(0));
        m.apply(Action::Click(2));
        assert_eq!(m.pending(), Some("event tt"));
        // Back (Esc) cancels too.
        m.apply(Action::Back);
        assert_eq!((m.page(), m.pending()), (Some(Page::Events), None));
        m.apply(Action::Click(2));
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("event tt".into())
        );
        // Ending an event is not asked.
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(0));
        assert_eq!(
            m.apply(Action::Click(3)),
            Effect::Command("event cancel".into())
        );
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(6));
        assert_eq!(m.page(), Some(Page::Top));
    }

    /// *Change the ride?* for a start alone says that it leaves the shared
    /// ride; alone, for a room of the server and for a host's switch of the
    /// world it does not.
    #[test]
    fn the_question_says_that_a_start_alone_leaves_the_shared_ride() {
        use super::super::places::{GO_COMMAND, Place, go_line, go_line_with};
        use super::super::rooms::{JOIN_COMMAND, join_line};
        use super::super::streamed::{OPEN_COMMAND, open_line_at};
        assert!(
            [GO_COMMAND, JOIN_COMMAND, OPEN_COMMAND]
                .iter()
                .all(|c| !c.contains(' '))
        );
        let p = Place::new("Vaduz", "town", 47.141, 9.521);
        let leaves = [
            open_line_at("https://h.invalid/root.json#32N", None),
            go_line(&p),
        ];
        let stays = [
            join_line("tuesday", 47.141, 9.521),
            go_line_with(&p, "tuesday"),
            "ride.switch --world x --free-ride".to_owned(),
        ];
        for platform in [Platform::Desktop, Platform::Browser] {
            for (mode, shared) in [
                (RideMode::Alone, false),
                (RideMode::Joined, true),
                (RideMode::Reconnecting, true),
            ] {
                let mut m = Menu::for_platform(platform);
                m.set_ride_mode(mode);
                let mut said = |line: &String| {
                    m.apply(Action::Open);
                    m.ask(line.clone());
                    let t = m.text();
                    m.apply(Action::Close);
                    t == LEAVE_SHARED_TEXT
                };
                for l in &leaves {
                    assert_eq!(said(l), shared, "{mode:?} {l}");
                }
                for l in &stays {
                    assert!(!said(l), "{mode:?} {l}");
                }
            }
        }
        for s in LEAVE_SHARED_TEXT {
            assert!(ocw_render::font::missing(s).is_empty());
        }
    }

    #[test]
    fn the_ride_page_follows_alone_joined_and_hosting() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        // Joined: Leave instead of Join; no hosting while on another server.
        m.set_ride_mode(RideMode::Joined);
        assert_eq!(
            labels(&m),
            [
                "Events",
                "Workouts",
                "Leave shared ride",
                "Strava recording",
                "Restart",
                "Back"
            ]
        );
        assert_eq!(m.apply(Action::Click(2)), Effect::Command("leave".into()));
        assert!(!m.is_open());
        // The connection lost: Stop reconnecting first (spec 6.2 *Rejoin*).
        m.set_ride_mode(RideMode::Reconnecting);
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        assert_eq!(
            labels(&m),
            [
                "Events",
                "Workouts",
                "Stop reconnecting",
                "Leave shared ride",
                "Strava recording",
                "Restart",
                "Back"
            ]
        );
        assert_eq!(
            m.apply(Action::Click(2)),
            Effect::Command("net.reconnect stop".into())
        );
        m.set_ride_mode(RideMode::Joined);
        // Hosting: the riders, the link, Stop – seven items.
        m.set_ride_mode(RideMode::Hosting { riders: 3 });
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        assert_eq!(
            m.labels(),
            [
                "Events",
                "Workouts",
                "Hosting – 3 riders",
                "Show join link",
                "Stop hosting",
                "Restart",
                "Back"
            ]
        );
        m.apply(Action::Click(2));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::RiderList)));
        m.apply(Action::Back);
        m.apply(Action::Click(3));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostLink)));
        m.apply(Action::Back);
        assert_eq!(
            m.apply(Action::Click(4)),
            Effect::Command("host stop".into())
        );
        // The focus stays on the page when items go.
        m.set_focus(6);
        m.set_ride_mode(RideMode::Joined);
        assert_eq!(m.focus(), 5);
        m.set_ride_mode(RideMode::Alone);
        // Join and Host open their pages.
        m.apply(Action::Click(2));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Join)));
        m.apply(Action::Back);
        m.apply(Action::Click(3));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostWorld)));
    }

    #[test]
    fn the_host_wizard_runs_its_line_and_opens_the_next_step() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        let rows = |p: sub::Page| {
            crate::host::rows(
                p,
                &crate::host::HostPlan::default(),
                &[crate::host::HostWorld::test_routes()],
                false,
            )
        };
        m.apply_with(Action::Click(3), rows);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostWorld)));
        assert_eq!(m.labels(), ["Test routes:  chosen", "Back"]);
        assert_eq!(
            m.apply_with(Action::Confirm, rows),
            Effect::Command("host.plan world 0".into())
        );
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostRoute)));
        // The plan is the default (the line runs in the app): no route chosen.
        assert_eq!(m.labels(), ["hills", "loop", "Back"]);
        m.apply_with(Action::Click(1), rows);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostTime)));
        // Back goes one step back.
        m.apply_with(Action::Back, rows);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostRoute)));
    }

    /// The shared menu model of both apps walks Host a ride over a streamed
    /// grid world (spec 4.7.4): the grid and its routes, no package.
    #[test]
    fn the_host_wizard_walks_a_grid_world_and_its_routes() {
        let grid = ocw_worldstore::grids::GridWorld::opened(
            "http://127.0.0.1:9/grid/2026.12.14/root.json#32N",
            "Fictional Valley",
            "2026.12.14",
            "32N",
            None,
            vec!["Up the Hill".into()],
        )
        .unwrap();
        let worlds = crate::host::host_worlds(&[grid]);
        let mut plan = crate::host::HostPlan::default();
        plan.apply(&["world", "0"], &worlds).unwrap();
        let rows = |p: sub::Page| crate::host::rows(p, &plan, &worlds, false);
        let mut m = Menu::default();
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply_with(Action::Click(3), rows);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostWorld)));
        assert_eq!(
            m.labels(),
            ["Fictional Valley:  chosen", "Test routes", "Back"]
        );
        assert_eq!(
            m.apply_with(Action::Confirm, rows),
            Effect::Command("host.plan world 0".into())
        );
        assert_eq!(
            m.labels(),
            [
                "Free ride:  chosen",
                "Import GPX ...",
                "Up the Hill",
                "Back"
            ]
        );
        assert_eq!(
            m.apply_with(Action::Click(2), rows),
            Effect::Command("host.plan route \"Up the Hill\"".into())
        );
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HostTime)));
    }

    #[test]
    fn settings_pages_change_values_with_left_and_right() {
        let (s, r) = (Settings::default(), riders());
        let mut m = Menu::default();
        act(&mut m, Action::Open, &s, &r);
        act(&mut m, Action::Click(5), &s, &r);
        assert_eq!(m.page(), Some(Page::Settings));
        // Display: value rows.
        act(&mut m, Action::Click(4), &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Display)));
        assert_eq!(m.labels().last().unwrap(), "Back");
        // HUD: its own page, the HUD switch first.
        act(&mut m, Action::Confirm, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Hud)));
        assert_eq!(m.labels()[0], "HUD:  < on >");
        assert_eq!(
            act(&mut m, Action::Right, &s, &r),
            Effect::Command("set display.hud off".into())
        );
        act(&mut m, Action::Back, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Display)));
        act(&mut m, Action::Down, &s, &r);
        assert_eq!(
            act(&mut m, Action::Left, &s, &r),
            Effect::Command("set display.units imperial".into())
        );
        assert_eq!(
            act(&mut m, Action::Confirm, &s, &r),
            Effect::Command("set display.units imperial".into())
        );
        // A row without left / right (the Back item): nothing.
        act(&mut m, Action::Up, &s, &r);
        act(&mut m, Action::Up, &s, &r);
        assert_eq!(m.focus(), m.item_count() - 1);
        assert_eq!(act(&mut m, Action::Right, &s, &r), Effect::None);
        // Back (the item) returns to Settings.
        assert_eq!(act(&mut m, Action::Confirm, &s, &r), Effect::None);
        assert_eq!(m.page(), Some(Page::Settings));
        // Devices: one page for every device (decision of 2026-12-11; its
        // rows come from the app, `menu::devices`).
        let devices = m.labels().iter().position(|l| l == "Devices").unwrap();
        assert_eq!(act(&mut m, Action::Click(devices), &s, &r), Effect::None);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Devices)));
        // Left / right do nothing on pages without value rows.
        let mut top = Menu::default();
        top.apply(Action::Open);
        assert_eq!(top.apply(Action::Right), Effect::None);
    }

    /// *Workshop* opens the workshop scene (spec §14 Phase 4, 4A): the
    /// menu closes and runs `workshop open`; the rider list stays
    /// reachable (`menu workshop-page`).
    #[test]
    fn workshop_opens_the_scene() {
        let mut m = Menu::default();
        m.apply(Action::Open);
        assert_eq!(m.items()[3].label, "Workshop");
        assert_eq!(
            m.apply(Action::Click(3)),
            Effect::Command("workshop open".into())
        );
        assert!(!m.is_open());
        assert_eq!(m.apply(Action::RiderPage), Effect::Opened);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Riders)));
        assert_eq!(m.depth(), 2);
        assert_eq!(m.apply(Action::RiderPage), Effect::None, "already open");
        // The browser's riders have no profiles: the one who rides.
        let mut b = Menu::for_platform(Platform::Browser);
        assert_eq!(b.apply(Action::RiderPage), Effect::Opened);
        assert_eq!(b.page(), Some(Page::Sub(sub::Page::OwnRider)));
        // The workshop app has them, in the page's storage.
        let mut w = Menu::for_platform(Platform::Browser);
        w.set_workshop_app(true);
        assert_eq!(w.apply(Action::RiderPage), Effect::Opened);
        assert_eq!(w.page(), Some(Page::Sub(sub::Page::Riders)));
    }

    /// An app's question opens the menu at its page (Strava's waiting
    /// recordings, spec §2.8.1); Back leads to the top page.
    #[test]
    fn the_menu_opens_at_a_question() {
        let mut m = Menu::default();
        assert_eq!(
            m.apply(Action::OpenSub(sub::Page::StravaWaiting)),
            Effect::Opened
        );
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::StravaWaiting)));
        assert_eq!(m.depth(), 2);
        assert_eq!(
            m.apply(Action::OpenSub(sub::Page::HistoryRide(1))),
            Effect::None,
            "already open"
        );
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::HistoryRide(1))));
        m.apply(Action::Back);
        assert_eq!(m.page(), Some(Page::Top));
    }

    #[test]
    fn tabs_switch_between_the_settings_pages() {
        let (s, r) = (Settings::default(), riders());
        let mut m = Menu::default();
        act(&mut m, Action::RiderPage, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Riders)));
        assert_eq!(m.depth(), 2);
        act(&mut m, Action::TabNext, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Controls)));
        act(&mut m, Action::TabPrev, &s, &r);
        act(&mut m, Action::TabPrev, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Strava)), "wraps");
        assert_eq!(m.depth(), 2, "tabs replace the page");
        // Not on the top page.
        let mut top = Menu::default();
        top.apply(Action::Open);
        top.apply(Action::TabNext);
        assert_eq!(top.page(), Some(Page::Top));
    }

    /// The browser's tabs skip the Riders and Strava pages (no rider
    /// profiles, Strava's account needs the desktop app – 11.4.3 T6 found
    /// their rows running commands the browser does not have); `menu
    /// strava` does not open it either.
    #[test]
    fn the_browsers_tabs_leave_out_riders_and_strava() {
        let (s, r) = (Settings::default(), riders());
        let mut m = Menu::for_platform(Platform::Browser);
        m.apply(Action::OpenSub(sub::Page::Display));
        let mut seen = Vec::new();
        for _ in 0..sub::Page::TABS.len() {
            act(&mut m, Action::TabNext, &s, &r);
            seen.push(m.page());
        }
        assert_eq!(
            seen,
            [
                sub::Page::Controls,
                sub::Page::Devices,
                sub::Page::Audio,
                sub::Page::Display,
                sub::Page::Controls,
                sub::Page::Devices,
            ]
            .map(|p| Some(Page::Sub(p)))
        );
        act(&mut m, Action::TabPrev, &s, &r);
        act(&mut m, Action::TabPrev, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Display)), "wraps");
        m.apply(Action::OpenSub(sub::Page::Strava));
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Display)));
        for p in [sub::Page::Riders, sub::Page::Rider(0), sub::Page::Strava] {
            assert!(!p.on(Platform::Browser) && p.on(Platform::Desktop), "{p:?}");
        }
    }

    /// `menu workshop-page` opened the page that chose the rider; it opens
    /// the riders (Settings → Account → Rider profiles), who can still be
    /// chosen, edited and deleted there (4T).
    #[test]
    fn the_riders_page_chooses_and_edits_a_rider() {
        let s = Settings::default();
        let mut r = riders();
        let mut m = Menu::default();
        act(&mut m, Action::RiderPage, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Riders)));
        assert_eq!(m.labels()[0], "Alex:  78 kg - riding");
        // The other one rides: two presses.
        let mut other = m.clone();
        act(&mut other, Action::Click(1), &s, &r);
        assert_eq!(other.page(), Some(Page::Sub(sub::Page::Rider(1))));
        let ride = other.labels().iter().position(|l| l.starts_with("Ride as"));
        assert_eq!(
            act(&mut other, Action::Click(ride.unwrap()), &s, &r),
            Effect::Command("riders.select \"Anna\"".into())
        );
        act(&mut m, Action::Click(0), &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Rider(0))));
        act(&mut m, Action::Down, &s, &r);
        assert_eq!(m.labels()[1], "Weight:  < 78 kg >");
        assert_eq!(
            act(&mut m, Action::Left, &s, &r),
            Effect::Command("riders.edit \"Alex\" --weight 77".into())
        );
        // Q / E from the editor: the tab after Riders.
        let mut tabbed = m.clone();
        act(&mut tabbed, Action::TabNext, &s, &r);
        assert_eq!(tabbed.page(), Some(Page::Sub(sub::Page::Controls)));
        // The rider was deleted: the editor goes back to the list.
        r.remove("Alex").unwrap();
        r.remove("Anna").unwrap();
        act(&mut m, Action::Hover(0), &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Riders)));
        assert_eq!(m.labels(), ["Add a rider", "Back"]);
        act(&mut m, Action::Back, &s, &r);
        assert_eq!(m.page(), Some(Page::Top));
    }

    #[test]
    fn sub_pages_fit_the_ten_foot_limits() {
        let (s, r) = (Settings::default(), riders());
        for p in sub::Page::TABS.into_iter().chain([sub::Page::Rider(0)]) {
            // Settings → Devices: its rows from the app's devices (none
            // here; one Devices menu, 2026-12-11).
            let rows = if p.is_devices_page() {
                super::super::devices::page_rows(p, &Default::default(), &s)
            } else {
                sub::rows(p, &s, &r)
            };
            assert!(!rows.is_empty() && rows.len() < 7, "{p:?}");
            for row in &rows {
                assert!(row_label(row).is_ascii(), "{p:?}: {row:?}");
            }
            for t in p.notes() {
                assert!(t.is_ascii(), "{p:?}: {t}");
            }
            assert!(p.title().is_ascii());
        }
    }

    /// *Join* on the line of a subscribed ride (spec 3.2.8 stage 9): in the
    /// start room it joins, over whatever is open, with the question about a
    /// missing trainer; in a ride it asks first, over a page and over another
    /// question too, and staying is what a second press does.
    #[test]
    fn the_line_of_a_ride_joins_in_the_room_and_asks_in_a_ride() {
        let line = "planned.join 5";
        let list = |trainer| RoomList {
            trainer,
            ..RoomList::default()
        };
        for closed in [false, true] {
            let mut m = Menu::default();
            m.set_room_list(Some(list(TrainerNow::TestRider)));
            if !closed {
                m.apply(Action::Open);
                m.apply(Action::OpenSub(sub::Page::PlannedRides));
            }
            assert_eq!(
                m.apply(Action::JoinPlanned(5)),
                Effect::Command(line.into())
            );
            assert_eq!(m.page(), Some(Page::Room));
            let mut m = Menu::default();
            m.set_room_list(Some(list(TrainerNow::Missing)));
            if !closed {
                m.apply(Action::Open);
            }
            assert_eq!(m.apply(Action::JoinPlanned(5)), Effect::None);
            assert_eq!(m.page(), Some(Page::NoTrainer));
            assert_eq!(m.pending(), Some(line));
            m.apply(Action::Back);
            assert_eq!(m.page(), Some(Page::Room), "closed {closed}");
        }
        // In a ride: closed, on a page, on another question.
        for before in [None, Some(Page::Ride), Some(Page::ConfirmSwitch)] {
            let mut m = Menu::default();
            if let Some(p) = before {
                m.apply(Action::Open);
                m.ask_on(p, "ride.switch --route hills".into());
                if p == Page::Ride {
                    m.pending = None;
                }
            }
            let e = m.apply(Action::JoinPlanned(5));
            let opened = before.is_none();
            assert_eq!(e, if opened { Effect::Opened } else { Effect::None });
            assert_eq!((m.page(), m.focus()), (Some(Page::JoinOpened), 1));
            let mut yes = m.clone();
            assert_eq!(m.apply(Action::Confirm), Effect::Closed, "it rides on");
            assert_eq!((m.page(), m.pending()), (None, None));
            assert_eq!(yes.apply(Action::Click(0)), Effect::Command(line.into()));
            assert!(!yes.is_open());
        }
    }

    #[test]
    fn every_page_fits_the_ten_foot_limits() {
        for platform in [Platform::Desktop, Platform::Browser] {
            for page in [
                Page::Top,
                Page::Ride,
                Page::Events,
                Page::HostBrowser,
                Page::Navi,
                Page::Settings,
                Page::ConfirmRestart,
                Page::ConfirmQuit,
                Page::EndRide,
                Page::ConfirmEndHosted,
                Page::JoinOpened,
                Page::RideEnded,
                Page::LoadingRide,
                Page::NotStarted,
                Page::ConfirmSwitch,
                Page::ConfirmEvent,
                Page::Captures,
                Page::WorkshopLocked,
                Page::Room,
                Page::RoomMore,
                Page::NoTrainer,
                Page::WaitTrainer,
            ] {
                let d = page.def();
                let menu = |mode, ends_in_room, room: Option<TrainerNow>| {
                    let mut m = Menu::for_platform(platform);
                    m.set_ride_mode(mode);
                    m.set_ends_in_room(ends_in_room);
                    m.set_room_list(room.map(|trainer| RoomList {
                        trainer,
                        public: true,
                        ..RoomList::default()
                    }));
                    m
                };
                let in_the_room = matches!(page, Page::Room | Page::RoomMore | Page::NoTrainer);
                for mode in [
                    RideMode::Alone,
                    RideMode::Joined,
                    RideMode::Reconnecting,
                    RideMode::Hosting { riders: 12 },
                ] {
                    for (ends, room) in [
                        (false, None),
                        (true, None),
                        (true, Some(TrainerNow::Missing)),
                        (true, Some(TrainerNow::TestRider)),
                    ] {
                        if in_the_room && room.is_none() {
                            continue;
                        }
                        let m = menu(mode, ends, room);
                        let n = d
                            .items
                            .iter()
                            .filter(|i| platform.shows(i) && i.when.shows(&m))
                            .count();
                        assert!(n > 0 && n <= 7, "{platform:?} {page:?} {mode:?}: {n}");
                    }
                }
                let m = menu(
                    RideMode::Alone,
                    false,
                    in_the_room.then_some(TrainerNow::Missing),
                );
                let items: Vec<&Item> = d
                    .items
                    .iter()
                    .filter(|i| platform.shows(i) && i.when.shows(&m))
                    .collect();
                assert!(d.initial_focus < items.len(), "{page:?}");
                // Every character has a glyph in the bundled UI font.
                for s in d.text.iter().chain(items.iter().map(|i| &i.label)) {
                    let missing = ocw_render::font::missing(s);
                    assert!(missing.is_empty(), "{page:?}: {s}: {missing:?}");
                }
                // Every sub page can be left with an item, not only with Back.
                if !matches!(page, Page::Top | Page::Room) {
                    let leaves = |i: &&Item| {
                        i.kind == ItemKind::Back
                            || (page.alone() || page == Page::JoinOpened)
                                && i.kind == ItemKind::Resume
                            || matches!(i.kind, ItemKind::Command { line, close: true }
                                if line == crate::menu::room::TO_ROOM)
                    };
                    assert!(items.iter().any(leaves), "{page:?}");
                }
            }
        }
    }

    /// The browser's menu (spec §14 Phase 10, B6): the same pages without
    /// what it cannot do, its downloads, the anonymous rider's locked
    /// workshop (Q5).
    #[test]
    fn the_browser_leaves_out_what_it_cannot_do() {
        let mut m = Menu::for_platform(Platform::Browser);
        m.apply(Action::Open);
        assert_eq!(
            labels(&m),
            [
                "Resume", "Ride", "World", "Workshop", "Navi", "Settings", "Captures"
            ]
        );
        m.apply(Action::Click(3));
        assert_eq!(m.page(), Some(Page::WorkshopLocked));
        assert_eq!(m.apply(Action::Confirm), Effect::None, "Back");
        m.apply(Action::Click(6));
        assert_eq!(m.page(), Some(Page::Captures));
        assert_eq!(
            m.apply(Action::Click(0)),
            Effect::Command("screenshot".into())
        );
        assert!(!m.is_open(), "closed for the picture");
        m.apply(Action::Open);
        m.apply(Action::Click(6));
        assert_eq!(
            m.apply(Action::Click(2)),
            Effect::Command("ride.save".into())
        );
        assert!(m.is_open());
        m.apply(Action::Close);
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        assert_eq!(
            labels(&m),
            [
                "Events",
                "Workouts",
                "Join a ride",
                "Host a ride",
                "Strava recording",
                "Back"
            ],
            "no Restart (a reload)"
        );
        // Hosting is dimmed: its page says why.
        assert_eq!(m.dimmed(), [false, false, false, true, false, false]);
        // The Strava recording works in the browser too (spec §2.8.1).
        assert_eq!(
            m.apply(Action::Click(4)),
            Effect::Command("strava.record".into())
        );
        m.apply(Action::Open);
        m.apply(Action::Click(1));
        m.apply(Action::Click(3));
        assert_eq!(m.page(), Some(Page::HostBrowser));
        assert!(m.page().unwrap().def().text[0].contains("desktop app"));
        m.apply(Action::Back);
        m.apply(Action::Back);
        m.apply(Action::Click(4));
        assert_eq!(
            labels(&m),
            ["Routes", "Training history", "Riders in this ride", "Back"]
        );
        m.apply(Action::Back);
        m.apply(Action::Click(5));
        assert_eq!(
            labels(&m),
            [
                "Account",
                "Controls, input mapping",
                "Devices",
                "Audio, voice",
                "Display",
                "Back"
            ]
        );
        // The desktop's are unchanged.
        let mut d = Menu::default();
        d.apply(Action::Open);
        assert_eq!(labels(&d).len(), 7);
        assert_eq!(labels(&d)[6], "Quit");
    }

    #[test]
    fn many_riders_are_paged() {
        let s = Settings::default();
        let mut r = Riders::default();
        for i in 0..8 {
            r.add(Rider {
                name: format!("Ada Rider {i}"),
                ..Rider::default()
            })
            .unwrap();
        }
        let mut m = Menu::default();
        act(&mut m, Action::RiderPage, &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Riders)));
        // 8 riders and Add a rider: three pages of four rows.
        let l = m.labels();
        assert!(l.len() <= MAX_ITEMS, "{l:?}");
        assert_eq!(&l[4..], ["Next (1/3)", "Back"]);
        act(&mut m, Action::Click(4), &s, &r);
        act(&mut m, Action::Click(5), &s, &r);
        let l = m.labels();
        assert_eq!(l[l.len() - 2], "Previous (3/3)");
        // A row's command still runs from a later page.
        let at = l.iter().position(|x| x == "Add a rider").expect("on it");
        let mut add = m.clone();
        assert!(matches!(
            act(&mut add, Action::Click(at), &s, &r),
            Effect::Command(c) if c.starts_with("riders.add ")
        ));
        // Back from a rider of the second page: the list keeps its page.
        act(&mut m, Action::Click(l.len() - 2), &s, &r);
        let second = m.labels();
        assert!(second.iter().any(|x| x == "Next (2/3)"), "{second:?}");
        act(&mut m, Action::Click(0), &s, &r);
        assert_eq!(m.page(), Some(Page::Sub(sub::Page::Rider(4))));
        act(&mut m, Action::Back, &s, &r);
        assert_eq!(m.labels(), second);
    }

    /// Touch mode in a short window (spec 3.2.2: rows a finger high, pages
    /// page earlier rather than shrink): with room for five items the
    /// Workshop's list shows two rows a page with Previous / Next and
    /// Back; the rows seen stay in view when the room changes; a list that
    /// fits keeps its single page; room for seven is the ten-foot rule.
    #[test]
    fn touch_mode_pages_fixed_pages_too() {
        // The browser's top page: seven items; an 800 x 450 window has room for
        // six finger-high ones (spec 3.2.2): two pages of four.
        let mut m = Menu::for_platform(Platform::Browser);
        m.apply(Action::Open);
        let all = m.labels();
        assert_eq!(all.len(), 7, "{all:?}");
        m.set_room(Some(6));
        assert_eq!(
            m.labels(),
            ["Resume", "Ride", "World", "Workshop", "Next (1/2)"]
        );
        assert_eq!(m.dimmed().len(), 5);
        // Next turns the page; Right too, Left back.
        m.apply(Action::Click(4));
        assert_eq!(
            m.labels(),
            ["Navi", "Settings", "Captures", "Previous (2/2)"]
        );
        assert_eq!(m.focus(), 3, "the focus stays on the page turner");
        m.apply(Action::Left);
        assert_eq!(m.labels()[0], "Resume");
        m.apply(Action::Right);
        assert_eq!(m.labels()[0], "Navi");
        // An item on the second page opens what it opens.
        m.apply(Action::Click(1));
        assert_eq!(m.page(), Some(Page::Settings));
        // Settings (five items and Back since spec 3.4.2 Q1) fits the room
        // of six: not paged.
        let l = m.labels();
        assert_eq!(l.len(), 6, "{l:?}");
        assert_eq!(l[5], "Back");
        // In a room of five it is paged; Back is on its last page.
        m.set_room(Some(5));
        let l = m.labels();
        assert_eq!(l.len(), 4, "{l:?}");
        assert_eq!(l[3], "Next (1/2)");
        m.apply(Action::Click(3));
        let l = m.labels();
        assert_eq!(&l[l.len() - 2..], ["Back", "Previous (2/2)"]);
        m.apply(Action::Click(l.len() - 2));
        assert_eq!(m.page(), Some(Page::Top));
        m.set_room(Some(6));
        // Room for all: as before.
        m.set_room(None);
        assert_eq!(m.labels(), all);
        assert!(m.focus() < 7);
    }

    #[test]
    fn touch_mode_pages_lists_earlier_where_the_window_is_short() {
        let s = Settings::default();
        let mut r = Riders::default();
        for i in 0..5 {
            r.add(Rider {
                name: format!("Bea Climber {i}"),
                ..Rider::default()
            })
            .unwrap();
        }
        let mut m = Menu::default();
        act(&mut m, Action::RiderPage, &s, &r);
        let all = m.labels();
        // Five riders and Add a rider: one page.
        assert_eq!(m.list_pages(), 1, "{all:?}");
        // Room for seven or more: as before.
        m.set_room(Some(7));
        assert_eq!(m.room(), None);
        assert_eq!(m.labels(), all);
        // Room for five: two rows a page.
        m.set_room(Some(5));
        let l = m.labels();
        assert!(l.len() <= 5, "{l:?}");
        assert_eq!(l, [all[0].as_str(), all[1].as_str(), "Next (1/3)", "Back"]);
        // Turn to the last page, then give it more room: the rows seen
        // stay on the page shown.
        act(&mut m, Action::Click(2), &s, &r);
        act(&mut m, Action::Click(3), &s, &r);
        let l = m.labels();
        assert_eq!(l[0], all[4]);
        assert_eq!(&l[l.len() - 2..], ["Previous (3/3)", "Back"]);
        m.set_room(Some(6));
        let l = m.labels();
        assert_eq!(l[0], all[3], "{l:?}");
        assert_eq!(&l[l.len() - 2..], ["Previous (2/2)", "Back"]);
        assert!(m.focus() < m.item_count());
        // Every row is still reachable page by page.
        m.set_room(Some(4));
        assert_eq!(m.labels()[0], all[3]);
        while let Some(prev) = m.labels().iter().position(|x| x.starts_with("Previous")) {
            act(&mut m, Action::Click(prev), &s, &r);
        }
        let mut seen = Vec::new();
        loop {
            let l = m.labels();
            assert!(l.len() <= 4, "{l:?}");
            seen.extend(
                l.iter()
                    .filter(|x| {
                        !x.starts_with("Previous") && !x.starts_with("Next") && *x != "Back"
                    })
                    .cloned(),
            );
            let Some(next) = l.iter().position(|x| x.starts_with("Next")) else {
                break;
            };
            act(&mut m, Action::Click(next), &s, &r);
        }
        assert_eq!(seen, all[..all.len() - 1]);
        // Back to no limit: one page again.
        m.set_room(None);
        assert_eq!(m.list_pages(), 1);
        assert_eq!(m.labels(), all);
    }
}
