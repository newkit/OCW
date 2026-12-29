//! The menu and console walk of spec 11.4.3 (T6), shared by the tests of
//! both apps: a crawler over the shared menu (`ocw_client::menu::model`
//! through this crate's [`crate::menu`] glue) from the top page, driven
//! by one input device only – the keys, a gamepad or touch (the menu
//! button and taps on the rows, the lists paged for 48 px rows as on a
//! phone) – and a runner that gives every registered console command its
//! `--help` and one run without arguments.
//!
//! The crawler follows every row and item that opens a page and records
//! the command line of every row that would run one (it never runs them:
//! a walk must not quit, restart, scan for devices or sign in); the apps'
//! tests check the pages reached against [`expect`] (every page of the
//! model, exhaustively: a new page does not compile until it says where
//! it is reached) and the lines against the registered commands.

use bevy::prelude::*;
use ocw_client::menu::model::{Action, ItemKind, Page, Platform};
use ocw_client::menu::pages::{self as sub, Activate};
use ocw_render::console::{ConsoleState, Permission};
use ocw_render::menu::{MenuFit, MenuPointer, MenuPointerEvent, MenuTouch, MenuView};
use ocw_render::navi_screens::{NaviScreen, NaviShown};

use crate::menu::{MenuState, sub_rows};
use ocw_render::vr::VrSession;
use ocw_xr::controllers::{ControllerState, Input, InputValue};

/// The one input device of a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// Esc, ↑ / ↓ (→ in a grid), Enter, Backspace.
    Keys,
    /// Start, D-pad down (right in a grid), South, East.
    Pad,
    /// The menu button, taps on the rows, the back gesture; the lists
    /// paged by the room of finger-sized rows ([`PHONE_HEIGHT_PX`]).
    Touch,
    /// The VR controllers (spec 14I *Sticks everywhere*, v-next): a
    /// headset's [`ControllerState`] each frame through the renderer's
    /// controller gamepad (`ocw_render::vr::controllers`, the path of both
    /// the desktop's OpenXR and WebXR) – the menu button, left-stick
    /// flicks, A (the left stick's click on a globe page, where A picks on
    /// the globe), B, the grips for the tabs.
    Vr,
}

impl Via {
    pub const ALL: [Via; 4] = [Via::Keys, Via::Pad, Via::Touch, Via::Vr];
}

/// The window height (logical px) of the touch walk: a phone held
/// landscape, where 48 px rows leave room for fewer than seven items.
pub const PHONE_HEIGHT_PX: f32 = 390.0;

/// What a walk found.
#[derive(Debug, Default, Clone)]
pub struct Walk {
    /// Every page reached, in the order of the first visit.
    pub reached: Vec<Page>,
    /// Pages a row opens together with a command the walk does not run
    /// (a device scan, a pairing): the page and the line.
    pub linked: Vec<(Page, String)>,
    /// Every command line a row or item would run (Confirm, ← / →, the
    /// questions' lines).
    pub lines: Vec<String>,
    /// What went wrong: an item the device could not focus, a link that
    /// did not open its page, Back that did not come back.
    pub problems: Vec<String>,
    /// Key presses, button presses or taps.
    pub inputs: usize,
    /// List pages turned (Next).
    pub turned: usize,
    /// Each page as shown (its items), in the order of the walk: for the
    /// failure messages.
    pub trace: Vec<String>,
}

impl Walk {
    /// Whether a page of `p`'s kind (same variant, any index) was reached
    /// or is linked.
    pub fn has_kind(&self, p: Page) -> bool {
        self.reached
            .iter()
            .chain(self.linked.iter().map(|(p, _)| p))
            .any(|r| same_kind(*r, p))
    }
}

/// The same page variant (indices and calendar months aside).
pub fn same_kind(a: Page, b: Page) -> bool {
    match (a, b) {
        (Page::Sub(a), Page::Sub(b)) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
        _ => std::mem::discriminant(&a) == std::mem::discriminant(&b),
    }
}

/// Where a page is reached from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// From the top page by every device.
    Walk,
    /// Only with data the test app does not have (a second rider, a
    /// connected device, a ride in the history …): may be reached.
    Data(&'static str),
    /// Opened by the app, not by a row (a question, a dialog).
    App(&'static str),
    /// By the Settings tabs (Q / E, LB / RB) or the app's own scene: the
    /// keys and the pad must reach it, touch has no tab gesture.
    Tabs(&'static str),
    /// Not on this platform: must not be reached.
    Absent(&'static str),
}

/// Every page of the model with where it is reached on `platform` – an
/// exhaustive match: a new page does not compile until it has its row
/// here (and in [`all_pages`]).
pub fn expect(page: Page, platform: Platform) -> Reach {
    use Reach::*;
    let desktop = platform == Platform::Desktop;
    let only_desktop = |why| if desktop { Walk } else { Absent(why) };
    let only_browser = |why| if desktop { Absent(why) } else { Walk };
    match page {
        Page::Top | Page::Ride | Page::Events | Page::Navi | Page::Settings => Walk,
        // Another ride: World → Change world (the browser rides the
        // page's world).
        // Since 4.7.5 E6 part 2 by a place of the built map (the server's
        // list; no test routes in the menu).
        Page::ConfirmSwitch if desktop => Data("a place in the server's list of what is built"),
        Page::ConfirmSwitch => Absent("the browser rides the page's world"),
        Page::ConfirmEvent => Walk,
        Page::HostBrowser => only_browser("the desktop hosts rides"),
        Page::ConfirmRestart => only_desktop("a reload restarts the browser app"),
        Page::ConfirmQuit if desktop => App("a start that has no room (the kiosk)"),
        Page::ConfirmQuit => Absent("the browser's tab closes"),
        // Where the start room is (spec 3.2.8); *Quit* elsewhere.
        Page::EndRide if desktop => Walk,
        Page::EndRide => App("a ride that can end in the start room"),
        Page::ConfirmEndHosted => App("a hosted ride others have joined ends"),
        Page::JoinOpened => App("the line of a subscribed ride, pressed in a ride"),
        Page::RideEnded => App("a route's end"),
        Page::LoadingRide | Page::NotStarted => App("a ride loaded from the start room"),
        // The start room's own pages (`ocw_ui::room`; walked in the desktop's
        // `room_list_tests`).
        Page::Room | Page::RoomMore => App("the start room"),
        Page::NoTrainer | Page::WaitTrainer => App("a ride from the start room without a trainer"),
        Page::Captures => only_browser("the desktop saves files"),
        Page::WorkshopLocked => only_browser("the desktop's workshop is a scene"),
        Page::ConfirmTrust => App("a world signed by an unknown key asks"),
        Page::ConfirmPatch => App("OCW Studio's question"),
        Page::ConfirmForget => Data("a trusted world key"),
        Page::ConfirmDelete => Data("a ride in the training history"),
        Page::ConfirmRegionDelete => Data("a downloaded region"),
        Page::ConfirmRegionCancel => Data("a region downloading"),
        Page::Sub(p) => expect_sub(p, platform),
    }
}

fn expect_sub(page: sub::Page, platform: Platform) -> Reach {
    use Reach::*;
    use sub::Page as P;
    let desktop = platform == Platform::Desktop;
    let only_desktop = |why| if desktop { Walk } else { Absent(why) };
    match page {
        P::Controls | P::Trainer | P::Display | P::Audio | P::Account => Walk,
        // The Settings tabs (Q / E, LB / RB) and the desktop's workshop
        // scene (its rider corner opens the Workshop page).
        P::Workshop => Tabs("the Settings tabs or the workshop scene"),
        P::Riders | P::Rider(_) | P::Bike(_) if desktop => {
            Tabs("the Settings tabs or the workshop scene")
        }
        // The browser's anonymous rider has no profiles (`riders.*`).
        P::Riders | P::Rider(_) => Absent("no rider profiles in the browser"),
        P::OwnRider => App("the workshop's Rider tab"),
        P::Bike(_) => Data("a rider profile (the desktop's riders)"),
        P::Strava if desktop => Walk,
        // Strava's account and API upload need the desktop app (2.8.1).
        P::Strava => Absent("Strava's account needs the desktop app"),
        // The Workshop page's Character row opens the dressing room's
        // Character tab instead (4C *Dressing room*, v7.96).
        P::Character
        | P::CharacterBody
        | P::CharacterFace
        | P::CharacterHair
        | P::CharacterHairAge
        | P::CharacterFacialHair
        | P::CharacterMakeup
        | P::CharacterPick(_) => Absent("the character is edited in the dressing room"),
        P::WorldHome => Walk,
        // Where to ride lists the places and Download for offline in both
        // apps (spec 3.2.1, 4.7.5 E6; no worlds since E6 part 2).
        P::Worlds => Walk,
        // Where to ride's places and About this place (spec 4.7.5 E6),
        // in both apps.
        P::PlacesFeatured | P::PlacesRecent | P::PlacesNear | P::PlaceInfo => Walk,
        // One world (spec 4.7.5 E6 part 2, O2 (a)): the world packages'
        // pages and World details are no longer in the menu (`world …`
        // commands for developers).
        P::WorldInfo
        | P::WorldSun
        | P::WorldSources
        | P::World(_)
        | P::WorldRoutes(_)
        | P::WorldParts(_)
        | P::WorldSource(_) => Absent("not in the menu since one world (4.7.5 E6 part 2)"),
        P::Weather | P::WeatherPresets | P::WeatherCustom | P::WeatherAir | P::WeatherReal => Walk,
        // The browser lists the page world's routes and the library's
        // (spec 2.7 Q1 (a)); saved rides and GPX import need files.
        P::Routes => Walk,
        P::Rides | P::GpxImport => only_desktop("files: desktop only"),
        // Opened by a GPX import (spec 2.7 stages 2 and 3).
        P::GpxPreview => App("a GPX import opens it"),
        P::Workouts => Walk,
        P::Voice | P::VoiceDevices | P::VoiceParticipants | P::VoiceSelect | P::AudioVoice => Walk,
        P::EchoTest => Walk,
        P::VoiceRider(_) => Data("a rider in the voice room"),
        P::VoiceBlocked => Walk,
        P::TimeMachine | P::Calendar(_) | P::CalendarDates(_) | P::Season => Walk,
        P::RidingAids
        | P::Bots
        | P::Graphics
        | P::ViewDistance
        | P::WorldDetail
        | P::Photographer => Walk,
        P::Performance => Walk,
        P::NaviList
        | P::NaviScreen(_)
        | P::NaviFields(_)
        | P::NaviPick(..)
        | P::NaviPickGroup(..)
        | P::NaviReset => Walk,
        P::Vr | P::NaviScreens | P::Accessibility | P::Hud | P::Camera => Walk,
        P::Folders => only_desktop("the browser has no folders"),
        P::RiderList => Walk,
        P::UnicornControls | P::UnicornFlight | P::TouchHand => Walk,
        P::Bindings | P::BindGroup(_) | P::BindReset => Walk,
        P::History | P::HistoryWeeks | P::HistoryMonths | P::HistoryBests => Walk,
        // Its row opens the list once there is a ride (else the Strava
        // tab's rides).
        P::HistoryRides => Data("a ride in the training history"),
        P::HistoryRide(_) | P::HistoryClimbs(_) | P::HistoryRideFile(_) => {
            Data("a ride in the training history")
        }
        P::HistoryWaiting => Data("Strava recordings waiting"),
        P::StravaWaiting => App("asked when Strava's credentials come"),
        P::EventRules => Walk,
        P::TrustedKeys => Walk,
        P::TrustedKey(_) => Data("a trusted world key"),
        // Settings → Devices and its role pages (one Devices menu,
        // 2026-12-11); the search is linked (its row starts a scan on the
        // desktop, the walk does not run it).
        P::Devices | P::Steering | P::DeviceSearch | P::Bridge => Walk,
        P::Device(_) => Data("a device found or remembered"),
        // ANT+ over USB on the desktop, over WebUSB in the browser.
        P::Ant => Walk,
        P::AntDriver | P::AntAccess => Data("an ANT stick that cannot be opened"),
        P::HeartRate => Walk,
        P::HeartRateScan => Walk,
        P::HeartRateSensor(_) => Data("a heart-rate sensor found"),
        P::Join => Walk,
        P::OpenRooms => App("the start room"),
        P::OpenRoom(_) => Data("an open room of the public server"),
        P::PlannedRides => App("the start room"),
        P::PlannedDays | P::PlannedDay(_) | P::PlannedRide(_) => {
            Data("a planned ride of the public server")
        }
        P::PlacesMore | P::PlaceCard | P::PlaceRoutes => App("the start room"),
        P::HostWorld | P::HostRoute | P::HostTime | P::HostWeather | P::HostOptions => {
            only_desktop("the desktop hosts rides")
        }
        P::HostSummary => only_desktop("the desktop hosts rides"),
        // Its row is on the route page of a streamed grid world.
        P::HostGpx => Data("a streamed grid world to host on"),
        P::HostLink => Data("hosting a ride"),
        // The OCW folder's questions (spec 3.2.4a): asked after a folder
        // change, and at the first start with data in the old places.
        P::FilesMove => App("asked when the OCW folder changes"),
        P::FilesMigrate => App("asked at the first start with data in the old places"),
        P::Traffic | P::TrafficMore => Walk,
        // World → Regions (spec 4.7.4 R-2; the desktop's under Change
        // world): the dropdowns as lists, the ready-made regions, the
        // download list; a region's page needs one in the list.
        P::Regions | P::RegionLevel(_) | P::RegionReady | P::RegionDownloads => Walk,
        P::RegionDownload(_) => Data("a region in the download list"),
        // Where to ride → Download for offline (spec 4.7.5 O1).
        P::OfflineArea => Walk,
    }
}

/// One page of every kind (the indexed ones with index 0), for the checks
/// over all pages.
pub fn all_pages() -> Vec<Page> {
    use sub::Page as P;
    let cal = ocw_client::menu::calendar::Cal::at((2026, 11, 30));
    let subs = [
        P::Controls,
        P::Trainer,
        P::Steering,
        P::DeviceSearch,
        P::Strava,
        P::Display,
        P::Audio,
        P::Riders,
        P::Rider(0),
        P::OwnRider,
        P::Workshop,
        P::Bike(0),
        P::Character,
        P::CharacterBody,
        P::CharacterFace,
        P::CharacterHair,
        P::CharacterHairAge,
        P::CharacterFacialHair,
        P::CharacterMakeup,
        P::WorldHome,
        P::Worlds,
        P::World(0),
        P::WorldRoutes(0),
        P::WorldParts(0),
        P::WorldInfo,
        P::WorldSun,
        P::WorldSources,
        P::WorldSource(0),
        P::Weather,
        P::WeatherPresets,
        P::WeatherCustom,
        P::WeatherAir,
        P::WeatherReal,
        P::Routes,
        P::Rides,
        P::GpxImport,
        P::GpxPreview,
        P::Workouts,
        P::Voice,
        P::VoiceDevices,
        P::VoiceParticipants,
        P::VoiceRider(0),
        P::VoiceBlocked,
        P::VoiceSelect,
        P::AudioVoice,
        P::EchoTest,
        P::TimeMachine,
        P::Calendar(cal),
        P::CalendarDates(cal),
        P::Season,
        P::RidingAids,
        P::Bots,
        P::Folders,
        P::FilesMove,
        P::FilesMigrate,
        P::Graphics,
        P::ViewDistance,
        P::WorldDetail,
        P::Photographer,
        P::Performance,
        P::Vr,
        P::NaviScreens,
        P::NaviList,
        P::NaviScreen(NaviScreen::Ride),
        P::NaviFields(NaviScreen::Ride),
        P::NaviPick(NaviScreen::Ride, 0),
        P::NaviPickGroup(NaviScreen::Ride, 0, 0),
        P::NaviReset,
        P::RiderList,
        P::Account,
        P::UnicornControls,
        P::TouchHand,
        P::UnicornFlight,
        P::Bindings,
        P::BindGroup(0),
        P::BindReset,
        P::Accessibility,
        P::Camera,
        P::Hud,
        P::History,
        P::HistoryRides,
        P::HistoryRide(0),
        P::HistoryClimbs(0),
        P::HistoryRideFile(0),
        P::HistoryWeeks,
        P::HistoryMonths,
        P::HistoryBests,
        P::HistoryWaiting,
        P::StravaWaiting,
        P::EventRules,
        P::TrustedKeys,
        P::TrustedKey(0),
        P::Devices,
        P::Device(0),
        P::Bridge,
        P::Ant,
        P::AntDriver,
        P::AntAccess,
        P::HeartRate,
        P::HeartRateScan,
        P::HeartRateSensor(0),
        P::Join,
        P::OpenRooms,
        P::OpenRoom(0),
        P::PlannedRides,
        P::PlannedDays,
        P::PlannedDay(20_000),
        P::PlannedRide(0),
        P::PlacesMore,
        P::PlaceCard,
        P::PlaceRoutes,
        P::HostWorld,
        P::HostRoute,
        P::HostTime,
        P::HostWeather,
        P::HostOptions,
        P::HostSummary,
        P::HostLink,
        P::HostGpx,
        P::Traffic,
        P::TrafficMore,
        P::Regions,
        P::RegionLevel(0),
        P::RegionReady,
        P::RegionDownloads,
        P::RegionDownload(0),
        P::OfflineArea,
        P::PlacesFeatured,
        P::PlacesRecent,
        P::PlacesNear,
        P::PlaceInfo,
    ];
    [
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
        Page::Room,
        Page::RoomMore,
        Page::NoTrainer,
        Page::WaitTrainer,
        Page::ConfirmSwitch,
        Page::ConfirmEvent,
        Page::Captures,
        Page::WorkshopLocked,
        Page::ConfirmTrust,
        Page::ConfirmForget,
        Page::ConfirmDelete,
        Page::ConfirmRegionDelete,
        Page::ConfirmRegionCancel,
        Page::ConfirmPatch,
    ]
    .into_iter()
    .chain(subs.into_iter().map(Page::Sub))
    .chain(ocw_client::menu::character::Attr::ALL.map(|a| Page::Sub(P::CharacterPick(a))))
    .collect()
}

/// The checks of a walk on `platform`: every [`Reach::Walk`] page
/// reached (or linked), no [`Reach::Absent`] page reached, every page
/// reached one of [`all_pages`]' kinds, no problem on the way. Returns
/// the failures, one line each.
pub fn verdict(walk: &Walk, platform: Platform, via: Via) -> Vec<String> {
    let mut out: Vec<String> = walk
        .problems
        .iter()
        .map(|p| format!("{platform:?} by {via:?}: {p}"))
        .collect();
    let all = all_pages();
    for p in &all {
        match expect(*p, platform) {
            Reach::Tabs(why) if via != Via::Touch && !walk.has_kind(*p) => {
                out.push(format!(
                    "{platform:?} by {via:?}: {p:?} not reached ({why})"
                ));
            }
            Reach::Walk if !walk.has_kind(*p) => {
                out.push(format!("{platform:?} by {via:?}: {p:?} not reached"));
            }
            Reach::Absent(why) if walk.has_kind(*p) => {
                out.push(format!(
                    "{platform:?} by {via:?}: {p:?} reached, but absent here ({why})"
                ));
            }
            _ => {}
        }
    }
    for r in &walk.reached {
        if !all.iter().any(|p| same_kind(*p, *r)) {
            out.push(format!("{platform:?}: {r:?} is missing from all_pages()"));
        }
    }
    out
}

/// The menu model as it is now.
fn menu(app: &App) -> &ocw_client::menu::model::Menu {
    &app.world().resource::<MenuState>().menu
}

/// Drives the menu with one device (also for the apps' own tests).
pub struct Driver {
    via: Via,
    pad: Option<Entity>,
    inputs: usize,
}

impl Driver {
    pub fn new(app: &mut App, via: Via) -> Self {
        let pad = (via == Via::Pad).then(|| app.world_mut().spawn(Gamepad::default()).id());
        if via == Via::Touch {
            app.insert_resource(MenuTouch(true));
        }
        if via == Via::Vr {
            add_vr_controllers(app);
        }
        Self {
            via,
            pad,
            inputs: 0,
        }
    }

    fn key(&mut self, app: &mut App, k: KeyCode) {
        self.inputs += 1;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(k);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(k);
        keys.clear();
        app.update();
    }

    fn button(&mut self, app: &mut App, b: GamepadButton) {
        self.inputs += 1;
        let pad = self.pad.expect("the pad walk has a pad");
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .expect("the pad")
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(pad).expect("the pad");
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    }

    /// One VR input: the controllers as `f` sets them for a frame, then at
    /// rest for a frame.
    fn vr(&mut self, app: &mut App, f: impl FnOnce(&mut ControllerState)) {
        self.inputs += 1;
        vr_press(app, f);
    }

    /// Confirm in VR: A, or the left stick's click on a globe page (A picks
    /// on the globe there).
    fn vr_confirm(&mut self, app: &mut App) {
        let globe = app
            .world()
            .get_resource::<VrSession>()
            .is_some_and(|v| v.globe_open);
        let input = if globe {
            Input::LeftStickClick
        } else {
            Input::A
        };
        self.vr(app, |s| s.set(input, InputValue::Button(true)));
    }

    fn pointer(&mut self, app: &mut App, e: MenuPointerEvent) {
        self.inputs += 1;
        app.world_mut().resource_mut::<MenuPointer>().0.push(e);
        app.update();
        self.settle(app);
    }

    /// Touch: the room of finger-sized rows for the page shown, as the
    /// renderer measures it (the menu pages its lists by it next frame).
    fn settle(&mut self, app: &mut App) {
        if self.via != Via::Touch {
            return;
        }
        for _ in 0..2 {
            let view = app.world().resource::<MenuView>().clone();
            let room = ocw_render::menu::touch_room(&view, 16.0 / 9.0, 1.0, PHONE_HEIGHT_PX);
            let mut fit = app.world_mut().resource_mut::<MenuFit>();
            if fit.room == room {
                break;
            }
            fit.room = room;
            app.update();
        }
    }

    /// The menu button: Esc, Start, ☰.
    pub fn open(&mut self, app: &mut App) {
        match self.via {
            Via::Keys => self.key(app, KeyCode::Escape),
            Via::Pad => self.button(app, GamepadButton::Start),
            Via::Vr => self.vr(app, |s| s.set(Input::Menu, InputValue::Button(true))),
            Via::Touch => {
                // The menu button (☰, `crate::touch`): it queues Open.
                self.inputs += 1;
                app.world_mut()
                    .resource_mut::<MenuState>()
                    .queue(Action::Open);
                app.update();
                app.update();
                self.settle(app);
            }
        }
    }

    /// The next (`true`) or previous tab: E / Q, RB / LB.
    fn tab(&mut self, app: &mut App, next: bool) {
        match (self.via, next) {
            (Via::Keys, true) => self.key(app, KeyCode::KeyE),
            (Via::Keys, false) => self.key(app, KeyCode::KeyQ),
            (Via::Vr, next) => {
                let grip = if next {
                    Input::RightGrip
                } else {
                    Input::LeftGrip
                };
                self.vr(app, |s| s.set(grip, InputValue::Value(1.0)));
            }
            (_, true) => self.button(app, GamepadButton::RightTrigger),
            (_, false) => self.button(app, GamepadButton::LeftTrigger),
        }
    }

    /// One page back: Backspace, B, the back gesture.
    pub fn back(&mut self, app: &mut App) {
        match self.via {
            Via::Keys => self.key(app, KeyCode::Backspace),
            Via::Pad => self.button(app, GamepadButton::East),
            Via::Vr => self.vr(app, |s| s.set(Input::B, InputValue::Button(true))),
            Via::Touch => self.pointer(app, MenuPointerEvent::Back),
        }
    }

    /// One focus step: down, up, right (the D-pad's on a pad).
    fn nav(&mut self, app: &mut App, dir: Dir) {
        let (k, b) = match dir {
            Dir::Down => (KeyCode::ArrowDown, GamepadButton::DPadDown),
            Dir::Up => (KeyCode::ArrowUp, GamepadButton::DPadUp),
            Dir::Right => (KeyCode::ArrowRight, GamepadButton::DPadRight),
        };
        let flick = match dir {
            Dir::Down => [0.0, -0.95],
            Dir::Up => [0.0, 0.95],
            Dir::Right => [0.95, 0.0],
        };
        match self.via {
            Via::Keys => self.key(app, k),
            Via::Vr => self.vr(app, |s| s.set(Input::LeftStick, InputValue::Stick(flick))),
            _ => self.button(app, b),
        }
    }

    /// Focuses item `i` and confirms it; `false` if the device cannot
    /// focus it.
    pub fn select(&mut self, app: &mut App, i: usize) -> bool {
        if self.via == Via::Touch {
            self.pointer(app, MenuPointerEvent::Click(i));
            return true;
        }
        // A list moves with down (wrapping), a grid with right; the
        // calendar's buttons over its days are reached with up from the
        // days, then right along their row (right on a list's value row
        // would change its value).
        let phases: &[Dir] = if matches!(menu(app).page(), Some(Page::Sub(sub::Page::Calendar(_))))
        {
            &[Dir::Up, Dir::Right, Dir::Down, Dir::Right]
        } else if menu(app).grid_columns().is_some() {
            &[Dir::Right]
        } else {
            &[Dir::Down]
        };
        let n = menu(app).item_count().max(1);
        for dir in phases {
            let mut seen = vec![menu(app).focus()];
            for _ in 0..(n + 10) {
                if menu(app).focus() == i {
                    break;
                }
                self.nav(app, *dir);
                let f = menu(app).focus();
                if seen.contains(&f) {
                    break;
                }
                seen.push(f);
                // Up / down only to the target's row (the calendar's rows
                // are seven wide); along it with the next phase.
                if matches!(dir, Dir::Up | Dir::Down) && phases.len() > 1 && f.abs_diff(i) < 7 {
                    break;
                }
            }
            if menu(app).focus() == i {
                break;
            }
        }
        if menu(app).focus() != i {
            return false;
        }
        match self.via {
            Via::Keys => self.key(app, KeyCode::Enter),
            Via::Vr => self.vr_confirm(app),
            _ => self.button(app, GamepadButton::South),
        }
        true
    }

    /// Confirms the item called `name` (its number and value aside),
    /// turning a paged list to it.
    pub fn pick(&mut self, app: &mut App, name: &str) -> bool {
        self.find(app, name).is_some_and(|i| self.select(app, i))
    }

    /// The item called `name` on the page shown or another one of its list
    /// (first back to the list's start, then on).
    fn find(&mut self, app: &mut App, name: &str) -> Option<usize> {
        let mut turn = "Previous (";
        for _ in 0..40 {
            let labels = menu(app).labels();
            let called = |l: &String| {
                let l = l.split(':').next().unwrap_or_default();
                l == name || l.split_once(". ").is_some_and(|(_, l)| l == name)
            };
            if let Some(i) = labels.iter().position(called) {
                return Some(i);
            }
            let item = |t: &str| labels.iter().position(|l| l.starts_with(t));
            if item(turn).is_none() {
                turn = "Next (";
            }
            if !self.select(app, item(turn)?) {
                return None;
            }
        }
        None
    }

    /// Steps the value row called `name`: ← / →, or a tap on its arrow.
    fn step(&mut self, app: &mut App, name: &str, dir: i8) {
        let Some(i) = self.find(app, name) else {
            panic!("no {name:?}: {:?}", menu(app).labels());
        };
        if self.via == Via::Touch {
            self.pointer(app, MenuPointerEvent::Step(i, dir));
            return;
        }
        for _ in 0..menu(app).item_count() {
            if menu(app).focus() == i {
                break;
            }
            self.nav(app, Dir::Down);
        }
        let x = f32::from(dir);
        match self.via {
            Via::Keys if dir < 0 => self.key(app, KeyCode::ArrowLeft),
            Via::Keys => self.key(app, KeyCode::ArrowRight),
            Via::Vr => self.vr(app, |s| {
                s.set(Input::LeftStick, InputValue::Stick([0.95 * x, 0.0]))
            }),
            _ if dir < 0 => self.button(app, GamepadButton::DPadLeft),
            _ => self.button(app, GamepadButton::DPadRight),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Dir {
    Down,
    Up,
    Right,
}

/// What an item of the page shown does, for the walk.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    /// Opens this page (no command).
    Open(Page),
    /// Opens a page with a command line the walk runs (the host wizard's
    /// steps, which only remember the choice).
    OpenRun(Page),
    /// Opens a page with a command the walk does not run.
    Linked(Page, String),
    /// The next page of the list.
    Next,
    /// Nothing for the walk (Back, Previous, a command, a dimmed row).
    Stay,
}

/// The lines that open a page and may run in a walk: the host wizard
/// only remembers its choices (`host.plan`).
const RUN_IN_WALK: &[&str] = &["host.plan"];

/// The steps of the items shown, with the lines they would run.
fn steps(app: &App) -> (Vec<Step>, Vec<String>) {
    let m = menu(app);
    let labels = m.labels();
    let mut lines = Vec::new();
    let mut out = Vec::new();
    match m.page() {
        Some(Page::Sub(p)) => {
            let rows = sub_rows(app.world(), p);
            for (k, shown) in m.shown_rows().into_iter().enumerate() {
                let Some(r) = shown.and_then(|i| rows.get(i)) else {
                    out.push(if labels[k].starts_with("Next (") {
                        Step::Next
                    } else {
                        Step::Stay
                    });
                    continue;
                };
                // The calendar's arrows move its own focus and time (no
                // lines).
                if !matches!(p, sub::Page::Calendar(_)) {
                    lines.extend(r.left.iter().chain(r.right.iter()).cloned());
                }
                out.push(match &r.confirm {
                    Some(Activate::Open(t)) => Step::Open(Page::Sub(*t)),
                    Some(Activate::RunOpen(line, t)) => {
                        lines.push(line.clone());
                        let first = line.split_whitespace().next().unwrap_or_default();
                        if RUN_IN_WALK.contains(&first) {
                            Step::OpenRun(Page::Sub(*t))
                        } else {
                            Step::Linked(Page::Sub(*t), line.clone())
                        }
                    }
                    Some(Activate::Ask(line)) => {
                        lines.push(line.clone());
                        Step::Open(Page::ConfirmSwitch)
                    }
                    Some(Activate::AskForget(line)) => {
                        lines.push(line.clone());
                        Step::Open(Page::ConfirmForget)
                    }
                    Some(Activate::AskDelete(line)) => {
                        lines.push(line.clone());
                        Step::Open(Page::ConfirmDelete)
                    }
                    Some(Activate::AskRegionDelete(line)) => {
                        lines.push(line.clone());
                        Step::Open(Page::ConfirmRegionDelete)
                    }
                    Some(Activate::AskRegionCancel(line)) => {
                        lines.push(line.clone());
                        Step::Open(Page::ConfirmRegionCancel)
                    }
                    Some(
                        Activate::Command(line)
                        | Activate::Run(line)
                        | Activate::CommandBack(line)
                        | Activate::CommandBackTwo(line),
                    ) => {
                        lines.push(line.clone());
                        Step::Stay
                    }
                    Some(Activate::Disabled) | None => Step::Stay,
                });
                // An empty line runs nothing: named by its page and row.
                for l in lines.iter_mut().filter(|l| l.trim().is_empty()) {
                    *l = format!("<empty line: {p:?} / {}>", r.label);
                }
            }
        }
        Some(_) => {
            let items = m.items();
            for label in &labels {
                if label.starts_with("Next (") {
                    out.push(Step::Next);
                    continue;
                }
                let Some(item) = items.iter().find(|i| i.label == label) else {
                    out.push(Step::Stay);
                    continue;
                };
                out.push(match item.kind {
                    ItemKind::Open(p) | ItemKind::Dimmed(p) => Step::Open(p),
                    ItemKind::Hosting => Step::Open(Page::Sub(sub::Page::RiderList)),
                    ItemKind::AskEvent(line) => {
                        lines.push(line.to_owned());
                        Step::Open(Page::ConfirmEvent)
                    }
                    ItemKind::Command { line, .. } => {
                        lines.push(line.to_owned());
                        Step::Stay
                    }
                    ItemKind::EndRide(to) => {
                        lines.push(to.line().to_owned());
                        Step::Stay
                    }
                    ItemKind::RunOpen(line, p) => {
                        lines.push(line.to_owned());
                        Step::Linked(Page::Sub(p), line.to_owned())
                    }
                    ItemKind::RideAgain => {
                        lines.push(ocw_client::menu::room::RIDE_AGAIN.to_owned());
                        Step::Stay
                    }
                    ItemKind::AgainAlone => {
                        lines.push(ocw_client::menu::room::AGAIN_ALONE.to_owned());
                        Step::Stay
                    }
                    ItemKind::RideAnyway
                    | ItemKind::Resume
                    | ItemKind::Back
                    | ItemKind::RunPending
                    | ItemKind::RunPendingBack
                    | ItemKind::RunPendingLeaveRide => Step::Stay,
                });
            }
        }
        None => {}
    }
    (out, lines)
}

/// Walks the whole menu from the top page with one device (the menu is
/// closed before and after), or, in the start room, from its list, which
/// stands open (Back there opens *More*). The app must have this crate's menu
/// ([`crate::menu::MenuPlugin`]) and keys, pads and pointer as resources
/// (`ButtonInput<KeyCode>` without Bevy's input plugin, which would clear
/// the presses before the menu reads them).
pub fn walk(app: &mut App, via: Via) -> Walk {
    let mut d = Driver::new(app, via);
    let mut w = Walk::default();
    let room = menu(app).page() == Some(Page::Room);
    if !room {
        d.open(app);
    }
    if !room && menu(app).page() != Some(Page::Top) {
        w.problems.push(format!(
            "{via:?} did not open the menu: {:?}",
            menu(app).page()
        ));
        return w;
    }
    visit(app, &mut d, &mut w, 0);
    // Back from the top page closes the menu.
    d.back(app);
    let after = room.then_some(Page::RoomMore);
    if menu(app).page() != after {
        w.problems.push(format!(
            "Back on the top page left {:?} open",
            menu(app).page()
        ));
    }
    w.inputs = d.inputs;
    w.lines.sort();
    w.lines.dedup();
    w
}

/// Adds the VR controllers' gamepad to a walk's app: the renderer's
/// controller feed (`ocw_render::vr::controllers`) and the gamepad part of
/// Bevy's input plugin (the walk's apps have no input plugin, which would
/// clear the keys before the menu reads them).
pub fn add_vr_controllers(app: &mut App) {
    use bevy::input::gamepad::*;
    if app.world().contains_resource::<VrWalkFeed>() {
        return;
    }
    app.init_resource::<VrSession>()
        .init_resource::<VrWalkFeed>()
        .add_message::<GamepadEvent>()
        .add_message::<GamepadConnectionEvent>()
        .add_message::<GamepadButtonChangedEvent>()
        .add_message::<GamepadButtonStateChangedEvent>()
        .add_message::<GamepadAxisChangedEvent>()
        .add_message::<RawGamepadEvent>()
        .add_message::<RawGamepadAxisChangedEvent>()
        .add_message::<RawGamepadButtonChangedEvent>()
        .add_message::<GamepadRumbleRequest>()
        .add_systems(
            PreUpdate,
            (
                gamepad_connection_system,
                gamepad_event_processing_system.after(gamepad_connection_system),
            )
                .in_set(bevy::input::InputSystems),
        );
    ocw_render::vr::controllers::plugin(app);
    // The feed makes its gamepad on the first frame with controllers.
    app.world_mut().resource_mut::<VrSession>().controllers = Some(ControllerState::at_rest(true));
    app.update();
    app.update();
}

/// Marks an app whose VR controllers' gamepad [`add_vr_controllers`] added.
#[derive(Resource, Default)]
pub struct VrWalkFeed;

/// The controllers as `f` sets them for one frame, then at rest for one.
pub fn vr_press(app: &mut App, f: impl FnOnce(&mut ControllerState)) {
    let mut s = ControllerState::at_rest(true);
    f(&mut s);
    app.world_mut().resource_mut::<VrSession>().controllers = Some(s);
    app.update();
    app.world_mut().resource_mut::<VrSession>().controllers = Some(ControllerState::at_rest(true));
    app.update();
}

/// The left menu button (☰: `/user/hand/left/input/menu/click` in the
/// desktop's OpenXR mode; WebXR's left stick press while the menu is
/// closed, `PadReader`) opens the menu at the top page and closes it again
/// (spec 14I, v-next). Returns the problems.
pub fn vr_menu_button(app: &mut App) -> Vec<String> {
    add_vr_controllers(app);
    let mut out = Vec::new();
    let menu_btn = |s: &mut ControllerState| s.set(Input::Menu, InputValue::Button(true));
    vr_press(app, menu_btn);
    if menu(app).page() != Some(Page::Top) {
        out.push(format!("the menu button opened {:?}", menu(app).page()));
    }
    vr_press(app, menu_btn);
    if menu(app).is_open() {
        out.push(format!("the menu button left {:?} open", menu(app).page()));
    }
    out
}

/// The laser pointer's panel in a walk's app: 1.1 m ahead of an eye point
/// at (0, 1.5, 0), facing it (no layout in the walk's apps: the rows are
/// put on the panel's picture by [`laser_boxes`]).
fn laser_panel() -> ocw_xr::Pose {
    ocw_xr::pointer::menu_panel_pose(Vec3::new(0.0, 1.5, 0.0), 0.0)
}

/// Each shown item a row 44 px high down the panel's right half, the value
/// rows with their ‹ › arrows at the right end.
fn laser_boxes(app: &mut App) {
    let items = app.world().resource::<MenuView>().items.clone();
    let pitch = row_pitch(items.len());
    let row = |k: usize| [560.0, 20.0 + pitch * k as f32, 680.0, pitch - 4.0];
    let mut boxes = ocw_render::menu::MenuPanelBoxes {
        rows: (0..items.len()).map(|k| Some(row(k))).collect(),
        arrows: Vec::new(),
    };
    for (k, label) in items.iter().enumerate() {
        if ocw_render::menu::split_value(label).is_some() {
            let r = row(k);
            boxes.arrows.push((k, -1, [1060.0, r[1], 40.0, r[3]]));
            boxes.arrows.push((k, 1, [1180.0, r[1], 40.0, r[3]]));
        }
    }
    app.insert_resource(boxes);
}

/// The rows' pitch on the panel's picture for `n` items (px).
fn row_pitch(n: usize) -> f32 {
    (690.0 / n.max(1) as f32).min(48.0)
}

/// Item `k`'s row centre's height on the panel's picture (px).
fn row_y(app: &App, k: usize) -> f32 {
    let pitch = row_pitch(app.world().resource::<MenuView>().items.len());
    20.0 + pitch * k as f32 + (pitch - 4.0) / 2.0
}

/// One frame of the right hand aiming at the panel's picture point `at`
/// (px) with its trigger at `trigger` (and `f` for the rest), then the
/// frame the menu reads it in.
fn laser(app: &mut App, at: [f32; 2], trigger: f32, f: impl Fn(&mut ControllerState)) {
    use ocw_render::vr::pointer::VrPanel;
    use ocw_xr::pointer::Ray;
    laser_boxes(app);
    let p = VrPanel::menu();
    let to = laser_panel().transform_point(Vec3::new(
        (at[0] / p.px.x - 0.5) * p.size_m.x,
        (0.5 - at[1] / p.px.y) * p.size_m.y,
        0.0,
    ));
    let mut s = ControllerState::at_rest(true);
    s.set(Input::RightTrigger, InputValue::Value(trigger));
    f(&mut s);
    {
        let mut vr = app.world_mut().resource_mut::<VrSession>();
        vr.controllers = Some(s);
        vr.aim = [None, Some(Ray::towards(Vec3::new(0.2, 1.0, -0.3), to))];
    }
    app.update();
    app.update();
}

/// A pull of the trigger on item `k`'s row (aimed, pulled, let go).
fn laser_click(app: &mut App, k: usize) {
    let at = [700.0, row_y(app, k)];
    laser(app, at, 0.0, |_| {});
    laser(app, at, 1.0, |_| {});
    laser(app, at, 0.0, |_| {});
}

/// The VR laser pointer in an app's menu (spec 14I *Sticks everywhere*,
/// stage 2), through the app's glue: the shared pointer
/// (`ocw_render::vr::pointer`) on a panel, the renderer's controller
/// gamepad and the app's menu. The dot moves the focus, a pull on a row
/// opens its page, a drag along a value row steps its value, and with the
/// menu open the right stick neither rides nor moves the focus. Returns
/// the problems.
pub fn vr_laser(app: &mut App) -> Vec<String> {
    use bevy::input::gamepad::GamepadAxis;
    use ocw_render::vr::pointer::{VrPanel, VrPointer};
    add_vr_controllers(app);
    if !app.world().contains_resource::<VrPointer>() {
        ocw_render::vr::pointer::plugin(app);
    }
    let pose = laser_panel();
    let t = Transform::from_translation(pose.position).with_rotation(pose.orientation);
    app.world_mut().spawn((
        VrPanel::menu(),
        t,
        GlobalTransform::from(t),
        Visibility::Visible,
    ));
    let mut out = Vec::new();
    vr_press(app, |s| s.set(Input::Menu, InputValue::Button(true)));
    if menu(app).page() != Some(Page::Top) {
        return vec![format!("the menu did not open: {:?}", menu(app).page())];
    }
    // The dot on row 2: the focus follows.
    laser(app, [700.0, row_y(app, 2)], 0.0, |_| {});
    let focused = app.world().resource::<MenuView>().focused;
    if focused != 2 {
        out.push(format!("the dot on row 2 focused row {focused}"));
    }
    // The right stick in the menu: no ride, no focus move (stage 1 rode
    // and moved the focus with it).
    let at = [700.0, row_y(app, 2)];
    for _ in 0..4 {
        laser(app, at, 0.0, |s| {
            s.set(Input::RightStick, InputValue::Stick([0.9, -0.95]))
        });
    }
    let focused = app.world().resource::<MenuView>().focused;
    if focused != 2 {
        out.push(format!("the right stick moved the focus to {focused}"));
    }
    let mut pads = app
        .world_mut()
        .query_filtered::<&Gamepad, With<ocw_render::vr::controllers::VrPad>>();
    let ride = pads.iter(app.world()).next().map_or(0.0, |p| {
        p.get(GamepadAxis::LeftStickX)
            .unwrap_or(0.0)
            .abs()
            .max(p.get(GamepadAxis::LeftStickY).unwrap_or(0.0).abs())
    });
    if ride != 0.0 {
        out.push(format!("the right stick rode in the menu ({ride})"));
    }
    // A pull on each row that opens a page opens it; on the first page
    // with a value row, a drag along it steps the value.
    let (top_steps, _) = steps(app);
    let mut opened = 0;
    let mut dragged = false;
    for (k, step) in top_steps.iter().enumerate() {
        let Step::Open(want) = step else { continue };
        let want = *want;
        if menu(app).page() != Some(Page::Top) {
            break;
        }
        laser_click(app, k);
        let now = menu(app).page();
        if now.is_some_and(|p| same_kind(p, want)) {
            opened += 1;
        } else {
            out.push(format!("a pull on row {k} opened {now:?}, not {want:?}"));
            continue;
        }
        if !dragged {
            dragged = laser_drag_somewhere(app, &mut out, 1);
        }
        vr_press(app, |s| s.set(Input::B, InputValue::Button(true)));
    }
    if opened == 0 {
        out.push("no row opened its page by the pointer".into());
    }
    if !dragged {
        out.push("no page with a value row was reached by the pointer".into());
    }
    let clicks = app.world().resource::<VrPointer>().clicks;
    if clicks < opened {
        out.push(format!("{clicks} clicks for {opened} pages"));
    }
    out
}

/// On the page shown, or one opened from it by the pointer (`depth`
/// levels down), a drag along the first value row: it must step the
/// value and stay on its page. `true` when a value row was found.
fn laser_drag_somewhere(app: &mut App, out: &mut Vec<String>, depth: usize) -> bool {
    let now = menu(app).page();
    let value_row = app
        .world()
        .resource::<MenuView>()
        .items
        .iter()
        .position(|l| ocw_render::menu::split_value(l).is_some());
    if let (Some(Page::Sub(p)), Some(k)) = (now, value_row) {
        let before = app.world().resource::<MenuView>().items[k].clone();
        let row = menu(app).shown_rows().get(k).copied().flatten();
        let lines: Vec<String> = row
            .and_then(|i| sub_rows(app.world(), p).get(i).cloned())
            .map(|r| r.left.into_iter().chain(r.right).collect())
            .unwrap_or_default();
        let y = row_y(app, k);
        let step = ocw_xr::pointer::DRAG_STEP_PX;
        laser(app, [700.0, y], 0.0, |_| {});
        laser(app, [700.0, y], 1.0, |_| {});
        laser(app, [700.0 + 1.5 * step, y], 1.0, |_| {});
        laser(app, [700.0 - 1.5 * step, y], 1.0, |_| {});
        laser(app, [700.0 - 1.5 * step, y], 0.0, |_| {});
        let after = app.world().resource::<MenuView>().items.get(k).cloned();
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        let ran = lines.iter().any(|l| log.contains(l.as_str()));
        if after.as_ref() == Some(&before) && !ran {
            out.push(format!(
                "a drag along {before:?} on {p:?} changed nothing (lines {lines:?})"
            ));
        }
        if menu(app).page() != now {
            out.push(format!("the drag left {now:?} for {:?}", menu(app).page()));
        }
        return true;
    }
    if depth == 0 {
        return false;
    }
    let (here, _) = steps(app);
    for (k, step) in here.iter().enumerate().take(12) {
        let Step::Open(want) = step else { continue };
        let want = *want;
        if menu(app).page() != now {
            break;
        }
        laser_click(app, k);
        let opened = menu(app).page();
        if opened.is_some_and(|p| same_kind(p, want)) {
            let found = laser_drag_somewhere(app, out, depth - 1);
            vr_press(app, |s| s.set(Input::B, InputValue::Button(true)));
            if found {
                return true;
            }
        } else if opened != now {
            vr_press(app, |s| s.set(Input::B, InputValue::Button(true)));
        }
    }
    false
}

/// The deepest page stack a walk follows: the deepest page (a value of a
/// navi field) is nine down, and each Settings tab before its own counts
/// too.
const MAX_DEPTH: usize = 16;

fn visit(app: &mut App, d: &mut Driver, w: &mut Walk, depth: usize) {
    let Some(page) = menu(app).page() else {
        return;
    };
    if !w.reached.contains(&page) {
        w.reached.push(page);
    }
    if depth >= MAX_DEPTH {
        w.problems
            .push(format!("{page:?}: deeper than {MAX_DEPTH}"));
        return;
    }
    // Each page of a (paged) list; a page read again when the rows it
    // links to changed (the host wizard's choice).
    let mut tried: Vec<Page> = Vec::new();
    'turn: for _turn in 0..50 {
        let (list, lines) = steps(app);
        w.trace
            .push(format!("{page:?}: {}", menu(app).labels().join(" | ")));
        w.lines.extend(lines);
        let mut next = None;
        for (i, step) in list.iter().enumerate() {
            let target = match step {
                Step::Open(t) | Step::OpenRun(t) => *t,
                Step::Linked(t, line) => {
                    if !w.linked.iter().any(|(p, _)| p == t) {
                        w.linked.push((*t, line.clone()));
                    }
                    continue;
                }
                Step::Next => {
                    next = Some(i);
                    continue;
                }
                Step::Stay => continue,
            };
            if w.reached.contains(&target) || tried.contains(&target) {
                continue;
            }
            tried.push(target);
            let at = (menu(app).depth(), menu(app).labels());
            if !d.select(app, i) {
                w.problems.push(format!(
                    "{page:?}: item {i} ({}) cannot be focused",
                    at.1.get(i).cloned().unwrap_or_default()
                ));
                continue;
            }
            let now = menu(app).page();
            if !now.is_some_and(|n| same_kind(n, target)) || menu(app).depth() != at.0 + 1 {
                w.problems.push(format!(
                    "{page:?}: item {i} ({}) opened {now:?}, not {target:?}",
                    at.1.get(i).cloned().unwrap_or_default()
                ));
                if menu(app).depth() > at.0 {
                    d.back(app);
                }
                if !here(app, page, at.0) {
                    w.problems
                        .push(format!("{page:?}: lost the page after item {i}"));
                    return;
                }
                continue;
            }
            visit(app, d, w, depth + 1);
            d.back(app);
            if !here(app, page, at.0) {
                w.problems.push(format!(
                    "{page:?}: Back from {target:?} went to {:?}",
                    menu(app).page()
                ));
                return;
            }
            if steps(app).0 != list {
                continue 'turn;
            }
        }
        let Some(i) = next else {
            break;
        };
        let before = menu(app).labels();
        if !d.select(app, i) {
            w.problems
                .push(format!("{page:?}: the list's Next cannot be focused"));
            return;
        }
        w.turned += 1;
        if menu(app).labels() == before {
            w.problems
                .push(format!("{page:?}: Next did not turn the list"));
            return;
        }
    }
    tabs(app, d, w, page, depth);
}

/// Whether the menu shows `page` (its kind: the calendar's month moves)
/// at `depth`.
fn here(app: &App, page: Page, depth: usize) -> bool {
    menu(app).page().is_some_and(|p| same_kind(p, page)) && menu(app).depth() == depth
}

/// The Settings and Workshop tabs (Q / E, LB / RB): from a tab page the
/// next tab, walked, and back with the previous one. Touch has no tab
/// gesture: its walk reaches the tab pages through their rows only.
fn tabs(app: &mut App, d: &mut Driver, w: &mut Walk, page: Page, depth: usize) {
    let Page::Sub(p) = page else {
        return;
    };
    if d.via == Via::Touch || !sub::Page::TABS.contains(&p) {
        return;
    }
    let depth_now = menu(app).depth();
    d.tab(app, true);
    let next = menu(app).page();
    if next == Some(page) || menu(app).depth() != depth_now {
        w.problems
            .push(format!("{page:?}: the next tab opened {next:?}"));
        return;
    }
    if let Some(n) = next
        && !w.reached.contains(&n)
    {
        visit(app, d, w, depth + 1);
    }
    d.tab(app, false);
    if menu(app).page() != Some(page) {
        w.problems.push(format!(
            "{page:?}: the previous tab went to {:?}",
            menu(app).page()
        ));
    }
}

/// The names of the registered console commands (from `help`, with every
/// permission).
pub fn command_names(app: &mut App) -> Vec<String> {
    let lines = run(app, "help", Permission::Admin);
    lines
        .iter()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| {
            w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
        })
        .map(str::to_owned)
        .collect()
}

/// Runs `line` with `permission` (one frame, then one more for what it
/// queued) and returns the lines it printed.
pub fn run(app: &mut App, line: &str, permission: Permission) -> Vec<String> {
    // A marker line: the log is trimmed when it grows long, so the lines
    // after the last marker are this command's.
    const MARK: &str = "--- menu_walk ---";
    {
        let mut c = app.world_mut().resource_mut::<ConsoleState>();
        c.permission = permission;
        c.print(MARK);
        c.queue(line);
    }
    app.update();
    let log = app.world().resource::<ConsoleState>().log();
    let from = log.iter().rposition(|l| l == MARK).map_or(0, |i| i + 1);
    log[from..]
        .iter()
        .filter(|l| !l.starts_with("> "))
        .cloned()
        .collect()
}

/// The subcommands a command's help lists ("Commands:"), without `help`.
pub fn subcommands(help: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in help {
        let l = l.strip_prefix("error: ").unwrap_or(l);
        if l.trim_start().starts_with("Commands:") {
            inside = true;
            continue;
        }
        if inside {
            if l.trim().is_empty() || !l.starts_with(' ') {
                inside = false;
                continue;
            }
            if let Some(w) = l.split_whitespace().next()
                && w != "help"
            {
                out.push(w.to_owned());
            }
        }
    }
    out
}

/// One command's run in a [`console_walk`].
#[derive(Debug, Clone, Default)]
pub struct CommandRun {
    pub name: String,
    /// The subcommands whose `--help` printed a usage too.
    pub subcommands: Vec<String>,
    /// `--help` printed no usage (the command's or a subcommand's).
    pub no_help: Vec<String>,
    /// The panic of its `--help` or its run, if any.
    pub panic: Option<String>,
    /// Not run without arguments: why.
    pub skipped: Option<&'static str>,
    /// Without arguments it only says which it needs: its code did not run
    /// (a walk with arguments has to).
    pub needs_args: bool,
}

/// The message of a caught panic.
fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>()
        .cloned()
        .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "a panic".into())
}

/// Every registered command of the app `make` builds: its `--help` (and
/// each subcommand's) must print a usage, and a run without arguments
/// must not panic (`skip`: not run, with the reason – the help still is).
/// A panic is caught and the app built again for the next command.
pub fn console_walk(make: &dyn Fn() -> App, skip: &[(&str, &'static str)]) -> Vec<CommandRun> {
    let mut app = make();
    let names = command_names(&mut app);
    let mut out = Vec::new();
    for name in names {
        let mut r = CommandRun {
            name: name.clone(),
            ..Default::default()
        };
        let help = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let help = run(&mut app, &format!("{name} --help"), Permission::Admin);
            let mut no_help = Vec::new();
            if !help.iter().any(|l| l.contains("Usage:")) {
                no_help.push(name.clone());
            }
            let subs = subcommands(&help);
            for s in &subs {
                let h = run(&mut app, &format!("{name} {s} --help"), Permission::Admin);
                if !h.iter().any(|l| l.contains("Usage:")) {
                    no_help.push(format!("{name} {s}"));
                }
            }
            (subs, no_help)
        }));
        match help {
            Ok((subs, no_help)) => {
                r.subcommands = subs;
                r.no_help = no_help;
            }
            Err(e) => {
                r.panic = Some(format!("--help: {}", panic_text(e)));
                app = make();
                out.push(r);
                continue;
            }
        }
        if let Some((_, why)) = skip.iter().find(|(n, _)| *n == name) {
            r.skipped = Some(why);
            out.push(r);
            continue;
        }
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let said = run(&mut app, &name, Permission::Admin);
            app.update();
            app.update();
            said.iter()
                .any(|l| l.contains("required") || l.contains("requires a subcommand"))
        }));
        match ran {
            Ok(needs) => r.needs_args = needs,
            Err(e) => {
                r.panic = Some(panic_text(e));
                app = make();
            }
        }
        out.push(r);
    }
    out
}

/// The navi's settings through an app's menu by one device (spec 3.2 H3):
/// Map, Climb and Status off, Ride with four fields and power per kg in
/// the second, Totals first, an own screen with two fields. The settings
/// are then in the app's store; [`check_navi`] looks at the navi. Returns
/// the problems.
pub fn set_up_navi(app: &mut App, via: Via) -> Vec<String> {
    let mut d = Driver::new(app, via);
    let mut out = Vec::new();
    d.open(app);
    let mut go = |app: &mut App, d: &mut Driver, item: &str| {
        if !d.pick(app, item) {
            out.push(format!(
                "{via:?}: no {item:?} on {:?}: {:?}",
                menu(app).page(),
                menu(app).labels()
            ));
        }
    };
    for item in [
        "Settings",
        "Display",
        "HUD",
        "Navi screens",
        "Screens and fields",
    ] {
        go(app, &mut d, item);
    }
    for screen in ["Map", "Climb", "Status"] {
        go(app, &mut d, screen);
        go(app, &mut d, "Shown");
        d.back(app);
    }
    go(app, &mut d, "Totals");
    // From the fourth place to the first.
    for _ in 0..3 {
        d.step(app, "Place", -1);
    }
    d.back(app);
    go(app, &mut d, "Ride");
    d.step(app, "Layout", -1);
    for item in ["Fields", "Field 2", "Power", "Power per kg"] {
        go(app, &mut d, item);
    }
    d.back(app);
    d.back(app);
    go(app, &mut d, "Add own screen");
    d.step(app, "Layout", -1);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Close);
    for _ in 0..3 {
        app.update();
    }
    if menu(app).is_open() {
        out.push(format!("{via:?}: the menu stayed open"));
    }
    out
}

/// The bike computer in VR after [`set_up_navi`] and a restart (spec 3.2
/// H4): a tap on the left grip shows exactly the chosen screens in their
/// order with the chosen fields, also without room for the navi in the
/// window; grips pressed together (a recentring begun) and the grips in the
/// menu change nothing. Returns the problems.
pub fn check_vr_computer(app: &mut App) -> Vec<String> {
    use bevy::time::TimeUpdateStrategy;
    use ocw_render::navi_map::ShowMap;
    use ocw_render::vr::computer::{self, ScreenDraws};
    if !app.world().contains_resource::<AssetServer>() {
        app.add_plugins(AssetPlugin::default());
    }
    app.init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_resource::<ocw_render::navi_map::NaviMapInfo>()
        .init_resource::<ShowMap>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ));
    ocw_render::navi_screens::add(app);
    app.add_systems(Update, ocw_render::navi_screens::update_screens);
    computer::plugin(app);
    add_vr_controllers(app);
    app.world_mut().resource_mut::<VrSession>().shown = true;
    for _ in 0..200 {
        app.update();
        if app
            .world()
            .get_resource::<ocw_render::RideView>()
            .is_some_and(|v| v.local().is_some())
        {
            break;
        }
    }
    let grip = |i: Input| move |s: &mut ControllerState| s.set(i, InputValue::Value(1.0));
    let both = |s: &mut ControllerState| {
        s.set(Input::LeftGrip, InputValue::Value(1.0));
        s.set(Input::RightGrip, InputValue::Value(1.0));
    };
    // What the unit shows: its title and the fields' names. The navi on the
    // screen is the same device: the same top row, fields and values.
    let differ = std::cell::RefCell::new(Vec::new());
    // (The unit is drawn at most four times a second, so a running value –
    // the average speed – is the navi's again at its next picture.)
    let difference = |app: &App| {
        let v = app.world().resource::<ScreenDraws>().0.view.as_ref()?;
        let navi = app.world().resource::<NaviShown>();
        let texts: Vec<String> = v.body.cells.iter().map(|c| c.text()).collect();
        (navi.screen.is_some() && (navi.top != v.top || navi.text != texts.join(" | "))).then(
            || {
                format!(
                    "the navi {:?} {:?}, the unit {:?} {texts:?}",
                    navi.top, navi.text, v.top
                )
            },
        )
    };
    let shows = |app: &mut App| {
        app.update();
        let v = app.world().resource::<ScreenDraws>().0.view.clone();
        let mut other = difference(app);
        for _ in 0..60 {
            if other.is_none() {
                break;
            }
            app.update();
            other = difference(app);
        }
        differ.borrow_mut().extend(other);
        v.map_or((String::new(), Vec::new()), |v| {
            let names = v.body.cells.iter().map(|c| c.label.clone()).collect();
            (v.top.title, names)
        })
    };
    let mut out = Vec::new();
    app.world_mut().resource_mut::<ShowMap>().0 = false;
    app.update();
    let want: [(&str, &[&str]); 5] = [
        (
            "TOTALS 1/3",
            &[
                "Distance",
                "Climbed",
                "Avg speed",
                "Avg power",
                "Energy",
                "Clock",
            ],
        ),
        ("RIDE 2/3", &["Speed", "W per kg", "Cadence", "Heart rate"]),
        ("OWN 1 · 3/3", &["Power 3 s", "Heart rate"]),
        // Hidden: speed and power stay on the unit.
        ("", &["Speed", "Power"]),
        (
            "TOTALS 1/3",
            &[
                "Distance",
                "Climbed",
                "Avg speed",
                "Avg power",
                "Energy",
                "Clock",
            ],
        ),
    ];
    let mut check = |app: &mut App, what: &str, (title, names): (&str, &[&str])| {
        let (t, n) = shows(app);
        if t != title || n != names {
            out.push(format!("{what}: {t:?} with {n:?}, not {title:?} {names:?}"));
        }
    };
    for (i, w) in want.into_iter().enumerate() {
        vr_press(app, grip(Input::LeftGrip));
        check(app, &format!("left grip, press {}", i + 1), w);
    }
    // Both grips, let go before the recentring; then held long enough.
    for frames in [3, 40] {
        app.world_mut().resource_mut::<VrSession>().recentre_now = false;
        // The left one a little before the right one.
        let mut s = ControllerState::at_rest(true);
        grip(Input::LeftGrip)(&mut s);
        for _ in 0..frames {
            app.world_mut().resource_mut::<VrSession>().controllers = Some(s);
            app.update();
            both(&mut s);
        }
        vr_press(app, |_| ());
        check(app, &format!("both grips for {frames} frames"), want[4]);
        let asked = app.world().resource::<VrSession>().recentre_now;
        if asked != (frames == 40) {
            check(
                app,
                &format!("recentred {asked} after {frames} frames"),
                ("-", &[]),
            );
        }
    }
    // In the menu the grips switch its tabs.
    vr_press(app, |s| s.set(Input::Menu, InputValue::Button(true)));
    vr_press(app, grip(Input::LeftGrip));
    check(app, "a grip in the menu", want[4]);
    vr_press(app, |s| s.set(Input::Menu, InputValue::Button(true)));
    check(app, "the menu closed", want[4]);
    out.extend(differ.into_inner());
    out.extend(check_clock(app));
    out
}

/// The clock over the screens is the time of the place, on the navi and on
/// the unit in VR: set with the time machine's `time`, it says that minute.
/// Returns the problems.
fn check_clock(app: &mut App) -> Vec<String> {
    use ocw_render::vr::computer::ScreenDraws;
    let mut out = Vec::new();
    for (time, want) in [
        ("14:00", "☼ 14:00"),
        ("14:01", "☼ 14:01"),
        ("23:30", "● 23:30"),
    ] {
        run(app, &format!("time 2026-07-01 {time}"), Permission::Admin);
        for _ in 0..100 {
            app.update();
        }
        let navi = app.world().resource::<NaviShown>().top.clock.clone();
        let view = &app.world().resource::<ScreenDraws>().0.view;
        let vr = view.as_ref().map(|v| v.top.clock.clone());
        if navi != want || vr.as_deref() != Some(want) {
            out.push(format!(
                "at {time}: the navi says {navi:?}, the unit {vr:?}"
            ));
        }
    }
    out
}

/// What N shows after [`set_up_navi`], in the same app or after a restart
/// with its saved settings: exactly the chosen screens in their order with
/// the chosen fields, then the hidden navi. Returns the problems.
pub fn check_navi(app: &mut App) -> Vec<String> {
    use ocw_render::navi_map::{NaviMapInfo, ShowMap};
    use ocw_render::navi_screens::update_screens;
    // The walk's apps have no window: the navi's model runs as if there
    // were room for it.
    app.insert_resource(NaviMapInfo {
        rect: Some([0.0, 0.0, 254.0, 326.0]),
        ..default()
    })
    .init_resource::<ShowMap>();
    ocw_render::navi_screens::add(app);
    app.add_systems(Last, update_screens);
    for _ in 0..200 {
        app.update();
        if app
            .world()
            .get_resource::<ocw_render::RideView>()
            .is_some_and(|v| v.local().is_some())
        {
            break;
        }
    }
    let mut out = Vec::new();
    // Hidden, then N: the first screen.
    app.world_mut().resource_mut::<ShowMap>().0 = false;
    let screens: [(Option<NaviScreen>, &[&str]); 5] = [
        (
            Some(NaviScreen::Totals),
            &[
                "Distance",
                "Climbed",
                "Avg speed",
                "Avg power",
                "Energy",
                "Clock",
            ],
        ),
        (
            Some(NaviScreen::Ride),
            &["Speed", "W per kg", "Cadence", "Heart rate"],
        ),
        (Some(NaviScreen::Own(1)), &["Power 3 s", "Heart rate"]),
        (None, &[]),
        (
            Some(NaviScreen::Totals),
            &[
                "Distance",
                "Climbed",
                "Avg speed",
                "Avg power",
                "Energy",
                "Clock",
            ],
        ),
    ];
    for (n, (screen, labels)) in screens.into_iter().enumerate() {
        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::KeyN);
        }
        app.update();
        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(KeyCode::KeyN);
            keys.clear();
        }
        app.update();
        let shown = app.world().resource::<NaviShown>();
        let fields: Vec<&str> = shown.text.split(" | ").filter(|t| !t.is_empty()).collect();
        let fits = fields.len() == labels.len()
            && fields.iter().zip(labels).all(|(f, l)| f.starts_with(l));
        // The row over the screen says which one it is.
        let title = shown.top.title.clone();
        let named = screen.map_or(title.is_empty(), |s| {
            title.starts_with(&s.title().to_uppercase())
                && title.contains(&format!("{}/3", n % 4 + 1))
        });
        if !named {
            out.push(format!("N pressed {} times: the title {title:?}", n + 1));
        }
        if shown.screen != screen || !fits {
            out.push(format!(
                "N pressed {} times: {:?} with {fields:?}, not {screen:?} with {labels:?}",
                n + 1,
                shown.screen
            ));
        }
    }
    out
}
