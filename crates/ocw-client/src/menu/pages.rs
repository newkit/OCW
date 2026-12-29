//! The Settings and Workshop pages of the in-game menu (spec §3.2.1, M2)
//! as a Bevy-free model: each page is a list of rows; a row shows a label
//! and a value and says which console command line ← / → (change the
//! value) and Confirm run, or which page Confirm opens. Menu, console and
//! scripts therefore share one code path, and each row's command is
//! testable without Bevy.
//!
//! Integration point for the menu shell (M1): a menu page for Settings →
//! Controls / Trainer / Strava / Display / Riders and for the Workshop
//! renders [`rows`] for its [`Page`], maps the abstract actions Left /
//! Right / Confirm onto [`Row::left`] / [`Row::right`] / [`Row::confirm`]
//! and queues the command lines with `ConsoleState::queue`; `menu::model`
//! does this ([`crate::menu::model::Page::Sub`]).

use ocw_render::navi_screens::NaviScreen;
use ocw_world::network::ring::RingExit;

use crate::riders::Riders;
use crate::settings::{Kind, Settings, def};

/// A page of the Settings or Workshop menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Controls,
    Strava,
    Display,
    /// Volumes and the output device (M5; the devices come from the audio
    /// engine, see [`audio_rows`]).
    Audio,
    Riders,
    /// Editing one rider (index into the profiles).
    Rider(usize),
    /// Who rides now, whether a profile, the account's rider or neither:
    /// name, height, weight (rows: [`own_rider_rows`]; from the workshop's
    /// *Rider* tab, spec 14 Phase 4, 4T).
    OwnRider,
    Workshop,
    /// A rider's bike and look (index into the profiles; Workshop → Bike).
    Bike(usize),
    /// Workshop → Character (spec §14 Phase 4, 4N N10; rows from
    /// `menu::character`, for the active rider): its categories.
    Character,
    /// … the body: base body, shape (any; weight and height propose one,
    /// *Match my weight*).
    CharacterBody,
    /// … face and age: the face shape (4N Q35), the appearance age, skin,
    /// eye colour, glasses.
    CharacterFace,
    /// … hair: style, fringe, colour, hair tie (4S F4) and the page below.
    CharacterHair,
    /// … hair with age: *Grey hair with age* and the hairline (4S F4).
    CharacterHairAge,
    /// … facial hair: moustache, beard, their colour.
    CharacterFacialHair,
    /// … eyes and make-up: eye colour, lip colour, eyeliner (4S F3).
    CharacterMakeup,
    /// One attribute's choices as tiles (4N *Visual editor*): a grid, the
    /// focused tile shown on the rider at once, Confirm applies it.
    CharacterPick(super::character::Attr),
    /// World (top level, spec §3.2.1): change world, about this world,
    /// routes, time, weather (rows from `ride::world`, like the World
    /// pages below).
    WorldHome,
    /// World → Change world: the worlds found and the test routes.
    Worlds,
    /// One of them (index into the list): its default ride, free ride,
    /// routes, parts.
    World(usize),
    /// The routes of a world not ridden now (from its package summary).
    WorldRoutes(usize),
    /// The neighbouring packages of a world (spec §2.2.2).
    WorldParts(usize),
    /// World → About this world.
    WorldInfo,
    /// World → About → Sun and time at the rider.
    WorldSun,
    /// World → About → Data sources (the credits, spec §13).
    WorldSources,
    /// One source with its full notice (index into the credits).
    WorldSource(usize),
    /// Where to ride → Featured places: today's regions, a place each
    /// (spec 4.7.5 E6, W4 (c); rows from `places`, shared by both apps).
    PlacesFeatured,
    /// Where to ride → Recent places.
    PlacesRecent,
    /// Where to ride → Near me: the places around the rider.
    PlacesNear,
    /// Where to ride → About this place (W4): the place, its area path,
    /// local time, the region and the earth version.
    PlaceInfo,
    /// World → Weather: the weather machine (spec §14 Phase 9, S5; rows
    /// from `weather`): mode, presets, custom, transition, random weather.
    Weather,
    /// Weather → Presets: the 18 presets as a grid with icons.
    WeatherPresets,
    /// Weather → Custom: the sky (clouds, precipitation, fog).
    WeatherCustom,
    /// Custom → Wind and temperature.
    WeatherAir,
    /// Weather → Real weather (spec §14 Phase 9, S7): on / off, the data
    /// source, ride a day; the attribution under the title.
    WeatherReal,
    /// Navi → Routes: the routes of the loaded package and the user's.
    Routes,
    /// Navi → Rides: the saved rides with their Strava state.
    Rides,
    /// Navi → GPX import: GPX files to match onto the loaded package.
    GpxImport,
    /// An imported GPX before it is ridden (spec 2.7 stages 2 and 3; rows,
    /// text and map from `gpx_preview`): the progress, then the map, the
    /// report, the name, *Trim near home*, *Ride this route*, *Cancel*.
    GpxPreview,
    /// Ride → Workouts: start, skip and stop structured workouts.
    Workouts,
    /// Settings → Voice (M8; rows from `voice::page`): mute switches,
    /// volume, participants, devices.
    Voice,
    /// Voice → Devices and options.
    VoiceDevices,
    /// Voice → Participants: the riders in the voice room, each opens its
    /// page; the blocked riders at the end.
    VoiceParticipants,
    /// One participant (index into the voice room's list, spec §7.1.7
    /// Q9): Mute for me, the rider's volume, Block.
    VoiceRider(usize),
    /// Participants → Blocked riders: every rider blocked, here or not;
    /// Confirm unblocks.
    VoiceBlocked,
    /// Voice → Choose riders (spec §7.1.3, §7.1.7 Q19: one list for *My
    /// voice: Selected* and *I hear: selected*): the riders in the voice
    /// room with a check mark each, then the selected riders not here now.
    /// (The *Voice room* page of v4.51 is gone: its two settings are rows
    /// of the Voice page, Q16.)
    VoiceSelect,
    /// Audio → Voice: the voice volume and the echo test (spec §7 *Echo
    /// bot*; rows from `voice::page`, the Audio page is full).
    AudioVoice,
    /// Voice → Devices and options → Echo test (spec 7.1.14; rows from
    /// `voice::page`, the meters and the waveform drawn by the menu): the
    /// live microphone level, *Record and play back*, the test over the
    /// server's Echo bot, the voice threshold, the devices.
    EchoTest,
    /// World → Time machine (spec §14 Phase 9; rows from `timemachine`).
    TimeMachine,
    /// World → Time → Calendar (spec §14 Phase 9 S9a; rows and the grid
    /// from `menu::calendar`): the month shown, the focus day to open on,
    /// the time of day of the stepper.
    Calendar(super::calendar::Cal),
    /// Calendar → Dates: today, the equinoxes and solstices, the season
    /// starts of the place (in the shown year).
    CalendarDates(super::calendar::Cal),
    /// World → Time → Season (S9b, decision Q11): the seasons of the
    /// place as date jumps.
    Season,
    /// Controls → Bots and riding aids (spec §14 Phase 12C / 12D, 12G):
    /// chaotic bots, the proximity cue and arrow, the "last moment"
    /// warning, the camera shake.
    RidingAids,
    /// Settings → Controls → Bots and riding aids → Bots (decision
    /// 2026-12-13): how many bots, the range of their average power and
    /// how it is spread over them.
    Bots,
    /// Settings → Account → Folders (desktop; spec 3.2.4a): the OCW
    /// folder – the one folder for everything OCW saves – with *Change* (a
    /// folder picker) and *Default* (rows from `menu::files`).
    Folders,
    /// "Move your existing data … to the new folder?" after the OCW folder
    /// was changed (desktop; spec 3.2.4a; rows from `menu::files`).
    FilesMove,
    /// The first start's "Move your data into ~/OCW?" (desktop; spec
    /// 3.2.4a *First start*; rows from `menu::files`).
    FilesMigrate,
    /// Display → Graphics (spec §14 Phase 10 B7): the quality preset, the
    /// sky, fullscreen (the Display page is full).
    Graphics,
    /// Graphics → Render distance (spec §14 Phase 10, 10G; rows from
    /// `view_distance::rows`): the slider, the dynamic mode, the target.
    ViewDistance,
    /// Graphics → World detail (spec 4.6.2 Q1; the Graphics page is full):
    /// the sky and the ground detail beside and on the roads.
    WorldDetail,
    /// Graphics → Ride photographer (spec 2.11 Q5): the own photographer
    /// and whether the other riders' photographers are shown.
    Photographer,
    /// Display → Performance (spec 11.4.2 Q6 (c)): the performance graph
    /// and *Save performance report*.
    Performance,
    /// Display → HUD → VR headset (spec 14 Phase 11, X1; the Display and
    /// Graphics pages are full): the headset switch and the mirror
    /// (desktop), the bike computer's size and tilt (both apps).
    Vr,
    /// Display → HUD → Navi screens (spec 3.2 H2, H3; rows from
    /// `menu::navi`): the screens and fields, when the navi switches by
    /// itself, the map's zoom, the maximum heart rate, the reset.
    NaviScreens,
    /// … the list of the screens, *Add own screen*.
    NaviList,
    /// … one screen: on or off, its place, its layout, its fields.
    NaviScreen(NaviScreen),
    /// … what its fields show.
    NaviFields(NaviScreen),
    /// … a field's groups of values (the field's index), and one group.
    NaviPick(NaviScreen, u8),
    NaviPickGroup(NaviScreen, u8, u8),
    /// … back to the defaults.
    NaviReset,
    /// Navi → Riders in this ride (spec §14 Phase 13E, 12F; rows from
    /// `rider_list`): who rides, where, who flies, who is hurt.
    RiderList,
    /// Settings → Account (spec §9.1; rows from `crate::account`): one
    /// generic sign-in at the account server's page, with a code on a
    /// kiosk; signed in, manage the account on the server, sign out.
    Account,
    /// Controls → Touch and unicorn: touch mode (spec 3.2.2), touch
    /// steering (spec §3.2.3: auto / on / off, the zones' height, the
    /// controls), a row to the hand and haptics and one to the unicorn's
    /// page (the Controls page is full).
    UnicornControls,
    /// Touch and unicorn → Hand and haptics: the buttons' hand and the
    /// vibration (spec 3.2.3; their own page since touch mode took a row
    /// of Touch and unicorn, the ten-foot rule).
    TouchHand,
    /// Touch and unicorn → Unicorn mode: the unicorn's mouse and flight
    /// (spec 14 Phase 13B; its own page since haptics took the sixth row
    /// of Touch and unicorn, the ten-foot rule).
    UnicornFlight,
    /// Controls → Input mapping (spec 3.2.5, 3.2.1 M9): the groups of
    /// ride actions, the pad's Confirm button, reset.
    Bindings,
    /// One group of bindings (index into `bindings::Group::ALL`).
    BindGroup(usize),
    /// Input mapping → Reset to defaults (asks first).
    BindReset,
    /// Display → Accessibility (M9): HUD size, status colours, contrast,
    /// reduced motion, camera shake.
    Accessibility,
    /// Display → Camera (spec 3.2.6 C4): the perspective, the right
    /// stick, *Reset camera view after*, the stick's speed, invert Y.
    Camera,
    /// Display → HUD (spec §3.2 *Navigation map*): the HUD, the
    /// navigation map and its zoom, the GPS line.
    Hud,
    /// Navi → Training history (spec §14 Phase 7; rows from
    /// `menu::history`): rides, totals, personal bests.
    History,
    /// The rides, newest first.
    HistoryRides,
    /// One ride (index: 0 = the newest) with its power curve.
    HistoryRide(usize),
    /// The laps and climbs of a ride (spec 14 Phase 7, 7A).
    HistoryClimbs(usize),
    /// A ride's *Export or delete* page, where its page has no room for
    /// both rows (7A).
    HistoryRideFile(usize),
    /// Weekly totals.
    HistoryWeeks,
    /// Monthly totals.
    HistoryMonths,
    /// Personal bests: the power curve and the climbs.
    HistoryBests,
    /// The rides with Strava recordings waiting for the upload (spec
    /// §2.8.1 *Recording without Strava set up, uploaded later*: *Pick*);
    /// each opens its page, which uploads it.
    HistoryWaiting,
    /// "Upload N waiting recordings to Strava?" – Yes / Pick / No (asked
    /// once when more than three wait as the credentials come).
    StravaWaiting,
    /// "Start the event?" → Organiser rules (spec §14 Phase 12 K6): the
    /// rules of the events this rider starts (the `event.*` settings).
    EventRules,
    /// Settings → Account → Trusted world keys (spec §4.7 *User keys*;
    /// rows from `menu::trust`): the user keys trusted here.
    TrustedKeys,
    /// One of them (index): name, fingerprint, date; remove it.
    TrustedKey(usize),
    /// Settings → Devices (spec 3.2.1 *Devices*; rows from
    /// `menu::devices`): one place for every device, by role – Trainer,
    /// Heart rate, Steering, ANT+ and Search for devices (decision of
    /// 2026-12-11).
    Devices,
    /// Devices → Trainer: the trainer (or power meter) that gives the
    /// power, its sensors, the sensor bridge, SIM difficulty, the virtual
    /// trainer and the wheel.
    Trainer,
    /// Devices → Steering (rows from `menu::steering`): the steering
    /// device (Elite Sterzo Smart), its angle and battery.
    Steering,
    /// Devices → Search for devices: one search (Bluetooth and ANT+), the
    /// devices found, connected and remembered with their detected role.
    DeviceSearch,
    /// One of them (index into the list): connect or forget it.
    Device(usize),
    /// Devices → Trainer → the sensor bridge (spec 14 Phase 10, 10D.2; rows from
    /// `menu::devices`): the desktop shares its trainer with a browser (the
    /// code, the address, the paired browser); the browser uses a trainer
    /// of another device (the code, the state).
    Bridge,
    /// Devices → ANT+ (spec 3.4.1, 14 Phase 17; rows from
    /// `menu::devices`, the desktop only): the ANT USB stick's state and
    /// the ANT+ network key's entry.
    Ant,
    /// Devices -> ANT+ -> Driver for the ANT stick (Windows, when the stick
    /// cannot be opened; 14 Phase 17 Q7 (d)): Windows Update, or Zadig.
    AntDriver,
    /// Devices -> ANT+ -> Install access for the ANT stick (Linux, when
    /// opening fails for permission; 14 Phase 17 Q8 (b)): the udev rule.
    AntAccess,
    /// Settings → Trainer → Heart-rate sensor (spec 3.4.2; rows from
    /// `menu::heart_rate`): the paired sensor, its state and heart rate,
    /// Pair a different sensor, Reconnect at start, Forget sensor.
    HeartRate,
    /// Heart-rate sensor → Discover: ANT+ and Bluetooth at once, the
    /// sensors found.
    HeartRateScan,
    /// One found sensor (index into the Devices list): pair it.
    HeartRateSensor(usize),
    /// Ride → Join (spec §3.2.1; rows from `menu::join`): the link and
    /// fingerprint fields, Paste, Join, the recent servers.
    Join,
    /// The start room's *Open rooms* (spec 3.2.8; rows from
    /// `menu::open_rooms`): the public server's rooms, *Join with a link*,
    /// *Host a ride*.
    OpenRooms,
    /// One of them ([`super::open_rooms::key_of`] its id): its card.
    OpenRoom(u32),
    /// The start room's *Where to ride* (spec 3.2.8 stage 6; rows from
    /// `menu::where_to_ride`): the places its list has no room for,
    PlacesMore,
    /// ... the card of the chosen place,
    PlaceCard,
    /// ... and the routes that start near it.
    PlaceRoutes,
    /// The start room's *Planned rides* (spec 3.2.8 stage 7; rows from
    /// `menu::planned`): the rides the public server has planned,
    PlannedRides,
    /// ... the days that have some,
    PlannedDays,
    /// ... the rides of one (days since 1970-01-01 of the computer's clock),
    PlannedDay(i32),
    /// ... and one ride's card ([`super::open_rooms::key_of`] its number).
    PlannedRide(u32),
    /// Ride → Host a ride (rows from `crate::host`): the world …
    HostWorld,
    /// … the route or free ride …
    HostRoute,
    /// … date and time …
    HostTime,
    /// … the weather …
    HostWeather,
    /// … bots, access, port, sign-in …
    HostOptions,
    /// … and the summary with Start hosting.
    HostSummary,
    /// While hosting: the join link (Copy link, Stop hosting).
    HostLink,
    /// Host a ride → route → *Import GPX …* (spec 2.7 *GPX routes for
    /// hosted rides*, rows from `crate::gpx_host`): the import's progress,
    /// then the preview – the route on a small map (off-road parts in
    /// their own colour), the report, the name, trimming, *Host this
    /// route*.
    HostGpx,
    /// World → Traffic (spec 14 Phase 18, 18A; spec 3.4.2 Q1; rows from
    /// `menu::traffic`): the master switch, road traffic and driver
    /// manners (desktop), aircraft, UFOs.
    Traffic,
    /// Traffic → Sound and live data: the sounds, *Aircraft: live* and
    /// *Live traffic data* (dimmed until their sources are built).
    TrafficMore,
    /// World → Regions (spec 4.7.4 R-2; rows from `menu::regions`): the
    /// ready-made regions, the dropdowns, the selection's download, the
    /// download list.
    Regions,
    /// A dropdown of Regions opened as a list (index into the cascade's
    /// dropdowns): "All", then the listed areas.
    RegionLevel(usize),
    /// Regions → Ready-made regions.
    RegionReady,
    /// Regions → Downloads: the regions kept and downloading.
    RegionDownloads,
    /// One of them (index into the download list): pause, resume, update,
    /// cancel, delete.
    RegionDownload(usize),
    /// Where to ride → Download for offline (spec 4.7.5 O1 (b), O4 (a);
    /// rows from `menu::offline_area`): a rectangle on the globe snapped
    /// to 8 km blocks, its size, the download; the named regions as
    /// presets.
    OfflineArea,
}

impl Page {
    /// The pages with a tab (Settings sub pages and the Workshop).
    pub const TABS: [Page; 7] = [
        Page::Workshop,
        Page::Riders,
        Page::Controls,
        Page::Devices,
        Page::Audio,
        Page::Display,
        Page::Strava,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Controls => "Controls",
            Self::Trainer => "Trainer",
            Self::Strava => "Strava",
            Self::Display => "Display",
            Self::Audio => "Audio",
            Self::Riders => "Riders",
            Self::Rider(_) => "Rider",
            Self::OwnRider => "Name, height, weight",
            Self::Workshop => "Workshop",
            Self::Bike(_) => "Bike",
            Self::Character => "Character",
            Self::CharacterBody => "Character: body",
            Self::CharacterFace => "Character: face and age",
            Self::CharacterHair => "Character: hair",
            Self::CharacterHairAge => "Character: hair with age",
            Self::CharacterFacialHair => "Character: facial hair",
            Self::CharacterMakeup => "Character: eyes and make-up",
            Self::CharacterPick(a) => a.title(),
            Self::WorldHome => "World",
            Self::Worlds => "Where to ride",
            Self::World(_) => "World",
            Self::WorldRoutes(_) => "Routes of the world",
            Self::WorldParts(_) => "Parts of the world",
            Self::WorldInfo => "World details",
            Self::WorldSun => "Sun and time",
            Self::WorldSources => "Data sources",
            Self::WorldSource(_) => "Data source",
            Self::PlacesFeatured => "Featured places",
            Self::PlacesRecent => "Recent places",
            Self::PlacesNear => "Near me",
            Self::PlaceInfo => "About this place",
            Self::Weather => "Weather machine",
            Self::WeatherPresets => "Weather presets",
            Self::WeatherCustom => "Custom weather: sky",
            Self::WeatherAir => "Custom: wind, temperature",
            Self::WeatherReal => "Real weather",
            Self::Routes => "Routes",
            Self::Rides => "Rides",
            Self::GpxImport => "GPX import",
            Self::GpxPreview => "Imported GPX",
            Self::Workouts => "Workouts",
            Self::Voice => "Voice",
            Self::VoiceDevices => "Voice devices",
            Self::VoiceParticipants => "Voice participants",
            Self::VoiceRider(_) => "Voice: rider",
            Self::VoiceBlocked => "Blocked riders",
            Self::VoiceSelect => "Choose riders",
            Self::AudioVoice => "Audio: voice",
            Self::EchoTest => "Echo test",
            Self::TimeMachine => "Time machine",
            Self::Calendar(_) => "Calendar",
            Self::CalendarDates(_) => "Calendar: dates",
            Self::Season => "Season",
            Self::RidingAids => "Bots and riding aids",
            Self::Bots => "Bots",
            Self::Folders => "Folders",
            Self::FilesMove => "Move your data?",
            Self::FilesMigrate => "One folder for your data",
            Self::Graphics => "Graphics",
            Self::ViewDistance => "Render distance",
            Self::WorldDetail => "World detail",
            Self::Photographer => "Ride photographer",
            Self::Performance => "Performance",
            Self::Vr => "VR headset",
            Self::NaviScreens => "Navi screens",
            Self::NaviList => "Screens and fields",
            Self::NaviScreen(s) => super::navi::title(s),
            Self::NaviFields(_) => "Fields",
            Self::NaviPick(..) => "What the field shows",
            Self::NaviPickGroup(_, _, g) => super::navi::group_name(g),
            Self::NaviReset => "Reset the navi",
            Self::RiderList => "Riders in this ride",
            Self::Account => "Account",
            Self::UnicornControls => "Touch and unicorn mode",
            Self::UnicornFlight => "Unicorn mode",
            Self::TouchHand => "Hand and haptics",
            Self::Bindings => "Input mapping",
            Self::BindGroup(g) => crate::bindings::Group::ALL
                .get(g)
                .map_or("Keys", |g| g.label()),
            Self::BindReset => "Reset the input mapping?",
            Self::Accessibility => "Accessibility",
            Self::Camera => "Camera",
            Self::Hud => "HUD",
            Self::History => "Training history",
            Self::HistoryRides => "Rides",
            Self::HistoryRide(_) => "Ride",
            Self::HistoryClimbs(_) => "Laps and climbs",
            Self::HistoryRideFile(_) => "The ride's file",
            Self::HistoryWeeks => "Weekly totals",
            Self::HistoryMonths => "Monthly totals",
            Self::HistoryBests => "Personal bests",
            Self::HistoryWaiting => "Waiting recordings",
            Self::StravaWaiting => "Upload to Strava?",
            Self::EventRules => "Organiser rules",
            Self::TrustedKeys => "Trusted world keys",
            Self::TrustedKey(_) => "Trusted key",
            Self::Devices => "Devices",
            Self::Steering => "Steering",
            Self::DeviceSearch => "Search for devices",
            Self::Device(_) => "Device",
            Self::Bridge => "Sensor bridge",
            Self::Ant => "ANT+",
            Self::HeartRate => "Heart rate",
            Self::HeartRateScan => "Discover heart-rate sensors",
            Self::HeartRateSensor(_) => "Heart-rate sensor found",
            Self::AntDriver => "ANT stick driver",
            Self::AntAccess => "ANT stick access",
            Self::Join => "Join a ride",
            Self::OpenRooms => "Open rooms",
            // The room's name: from the app.
            Self::OpenRoom(_) => "Room",
            Self::PlacesMore => "More places",
            // The place's name: from the app.
            Self::PlaceCard => "Place",
            Self::PlaceRoutes => "Routes",
            Self::PlannedRides => "Planned rides",
            Self::PlannedDays => "Choose a day",
            // The day and the ride's name: from the app.
            Self::PlannedDay(_) => "Planned rides",
            Self::PlannedRide(_) => "Ride",
            Self::HostWorld => "Host a ride: world",
            Self::HostRoute => "Host a ride: route",
            Self::HostTime => "Host a ride: date and time",
            Self::HostWeather => "Host a ride: weather",
            Self::HostOptions => "Host a ride: options",
            Self::HostSummary => "Host a ride",
            Self::HostLink => "Hosting: join link",
            Self::HostGpx => "Host a ride: GPX route",
            Self::Traffic => "Traffic",
            Self::TrafficMore => "Traffic: sound, live data",
            Self::Regions => "Regions",
            Self::RegionLevel(_) => "Choose an area",
            Self::RegionReady => "Ready-made regions",
            Self::RegionDownloads => "Downloads",
            Self::RegionDownload(_) => "Downloaded region",
            Self::OfflineArea => "Download for offline",
        }
    }

    /// Where to ride's place pages (rows from `places`, shared).
    pub fn is_place_page(self) -> bool {
        matches!(
            self,
            Self::PlacesFeatured | Self::PlacesRecent | Self::PlacesNear | Self::PlaceInfo
        )
    }

    /// The Ride and Navi lists (rows from `ride::pages`) and the World
    /// pages: lists without values to change.
    pub fn is_ride_page(self) -> bool {
        matches!(
            self,
            Self::Routes
                | Self::Rides
                | Self::GpxImport
                | Self::Workouts
                | Self::HostWorld
                | Self::HostRoute
                | Self::PlacesFeatured
                | Self::PlacesRecent
                | Self::PlacesNear
                | Self::PlaceInfo
        ) || self.is_world_page()
    }

    /// The World pages (rows from `ride::world`).
    pub fn is_world_page(self) -> bool {
        matches!(
            self,
            Self::WorldHome
                | Self::Worlds
                | Self::World(_)
                | Self::WorldRoutes(_)
                | Self::WorldParts(_)
                | Self::WorldInfo
                | Self::WorldSun
                | Self::WorldSources
                | Self::WorldSource(_)
        )
    }

    /// The weather machine's pages (rows from `weather`, spec §14 Phase 9,
    /// S5).
    pub fn is_weather_page(self) -> bool {
        matches!(
            self,
            Self::Weather
                | Self::WeatherPresets
                | Self::WeatherCustom
                | Self::WeatherAir
                | Self::WeatherReal
        )
    }

    /// Pages laid out as a grid of this many columns (the preset grid);
    /// the arrows move in two directions, Back is the last cell.
    pub fn grid_columns(self) -> Option<usize> {
        match self {
            Self::WeatherPresets => Some(super::weather::GRID_COLUMNS),
            // The month grid moves by its own rules (`calendar::navigate`).
            Self::Calendar(_) => Some(super::calendar::COLUMNS),
            // The character editor's tiles (spec §14 Phase 4, 4N).
            Self::CharacterPick(a) => Some(a.columns()),
            _ => None,
        }
    }

    /// The training history's pages (rows from `menu::history`).
    pub fn is_history_page(self) -> bool {
        matches!(
            self,
            Self::History
                | Self::HistoryRides
                | Self::HistoryRide(_)
                | Self::HistoryClimbs(_)
                | Self::HistoryRideFile(_)
                | Self::HistoryWeeks
                | Self::HistoryMonths
                | Self::HistoryBests
                | Self::HistoryWaiting
                | Self::StravaWaiting
        )
    }

    /// The Input mapping pages (rows from [`binding_rows`]).
    pub fn is_binding_page(self) -> bool {
        matches!(self, Self::Bindings | Self::BindGroup(_) | Self::BindReset)
    }

    /// Whether `platform` has this page: rows opening it and the Settings
    /// tabs leave it out where it is not (spec 3.2.1: what a platform
    /// cannot do is left out).
    pub fn on(self, platform: super::model::Platform) -> bool {
        if platform == super::model::Platform::Desktop {
            return true;
        }
        // The browser's anonymous rider has no rider profiles (the desktop's
        // `riders.toml`, `riders.*`; 14 Phase 10 Q5) and Strava's account
        // and API upload need the desktop app (2.8.1: the browser uploads
        // in the browser, from a ride's page) – 11.4.3 T6 found their
        // rows running commands the browser does not have.
        !matches!(
            self,
            Self::Riders | Self::Rider(_) | Self::Strava | Self::FilesMove | Self::FilesMigrate
        )
    }

    /// Settings → Devices → Heart rate and its pages
    /// (`menu::heart_rate`).
    pub fn is_heart_rate_page(self) -> bool {
        matches!(
            self,
            Self::HeartRate | Self::HeartRateScan | Self::HeartRateSensor(_)
        )
    }

    /// The pages whose rows come from the app's devices (`menu::devices`,
    /// `menu::heart_rate`).
    pub fn is_devices_page(self) -> bool {
        matches!(
            self,
            Self::Devices
                | Self::Trainer
                | Self::Steering
                | Self::DeviceSearch
                | Self::Device(_)
                | Self::Bridge
                | Self::Ant
                | Self::AntDriver
                | Self::AntAccess
        ) || self.is_heart_rate_page()
    }

    /// The voice pages (rows from `voice::page`).
    pub fn is_voice_page(self) -> bool {
        matches!(
            self,
            Self::Voice
                | Self::VoiceDevices
                | Self::VoiceParticipants
                | Self::VoiceRider(_)
                | Self::VoiceBlocked
                | Self::VoiceSelect
                | Self::AudioVoice
                | Self::EchoTest
        )
    }

    /// One page up (the rider editor goes back to the list).
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Rider(_) => Some(Self::Riders),
            Self::Bike(_) | Self::Character => Some(Self::Workshop),
            Self::CharacterBody
            | Self::CharacterFace
            | Self::CharacterHair
            | Self::CharacterFacialHair
            | Self::CharacterMakeup => Some(Self::Character),
            Self::CharacterHairAge => Some(Self::CharacterHair),
            Self::CharacterPick(a) => Some(a.page()),
            Self::World(_) => Some(Self::Worlds),
            Self::WorldRoutes(i) | Self::WorldParts(i) => Some(Self::World(i)),
            Self::WorldSource(_) => Some(Self::WorldSources),
            // Where to ride's places (spec 4.7.5 E6).
            Self::PlacesFeatured | Self::PlacesRecent | Self::PlacesNear | Self::PlaceInfo => {
                Some(Self::Worlds)
            }
            Self::VoiceDevices | Self::VoiceParticipants | Self::VoiceSelect => Some(Self::Voice),
            Self::VoiceRider(_) | Self::VoiceBlocked => Some(Self::VoiceParticipants),
            Self::EchoTest => Some(Self::VoiceDevices),
            // The Echo rider on the road (spec 7 *Echo bot*), from the echo
            // test page (spec 7.1.14).
            Self::AudioVoice => Some(Self::EchoTest),
            // Settings → Audio, voice → Voice (spec 14 Phase 18: Traffic
            // took Voice's place on the Settings page).
            Self::Voice => Some(Self::Audio),
            Self::RidingAids | Self::UnicornControls | Self::Bindings => Some(Self::Controls),
            Self::Bots => Some(Self::RidingAids),
            Self::BindGroup(_) | Self::BindReset => Some(Self::Bindings),
            Self::Graphics | Self::Accessibility | Self::Hud | Self::Camera => Some(Self::Display),
            Self::Vr | Self::NaviScreens => Some(Self::Hud),
            Self::NaviList | Self::NaviReset => Some(Self::NaviScreens),
            Self::NaviScreen(_) => Some(Self::NaviList),
            Self::NaviFields(s) => Some(Self::NaviScreen(s)),
            Self::NaviPick(s, _) => Some(Self::NaviFields(s)),
            Self::NaviPickGroup(s, i, _) => Some(Self::NaviPick(s, i)),
            Self::ViewDistance | Self::WorldDetail | Self::Photographer | Self::Performance => {
                Some(Self::Graphics)
            }
            Self::TrustedKey(_) => Some(Self::TrustedKeys),
            // Settings → Devices (decision of 2026-12-11): the role pages,
            // ANT+ and the search under one page.
            Self::Trainer | Self::Steering | Self::DeviceSearch | Self::Ant => Some(Self::Devices),
            Self::Device(_) => Some(Self::DeviceSearch),
            Self::Bridge => Some(Self::Trainer),
            Self::AntDriver | Self::AntAccess => Some(Self::Ant),
            Self::HeartRateScan => Some(Self::HeartRate),
            Self::HeartRateSensor(_) => Some(Self::HeartRateScan),
            Self::OpenRoom(_) => Some(Self::OpenRooms),
            Self::PlacesMore | Self::PlaceCard => Some(Self::Worlds),
            Self::PlaceRoutes => Some(Self::PlaceCard),
            Self::PlannedDays | Self::PlannedDay(_) | Self::PlannedRide(_) => {
                Some(Self::PlannedRides)
            }
            Self::HostRoute => Some(Self::HostWorld),
            Self::HostTime => Some(Self::HostRoute),
            Self::HostWeather => Some(Self::HostTime),
            Self::HostOptions => Some(Self::HostWeather),
            Self::HostSummary => Some(Self::HostOptions),
            Self::HostGpx => Some(Self::HostRoute),
            Self::TrafficMore => Some(Self::Traffic),
            // World → Regions (spec 4.7.4 R-2).
            // Since 4.7.5 E6 part 2 under Where to ride → Download for
            // offline (the named regions are its presets).
            Self::OfflineArea => Some(Self::Worlds),
            Self::Regions | Self::RegionDownloads => Some(Self::OfflineArea),
            Self::RegionLevel(_) | Self::RegionReady => Some(Self::Regions),
            Self::RegionDownload(_) => Some(Self::RegionDownloads),
            // World → Traffic (spec 3.4.2 Q1: a condition of the ride, next
            // to Time and Weather).
            Self::Traffic => Some(Self::WorldHome),
            // Settings → Devices → Heart rate (spec 3.4.2).
            Self::HeartRate => Some(Self::Devices),
            // Where to ride → About this place → World details (spec
            // 4.7.5 E6; the desktop's page of the world ridden now).
            Self::WorldInfo => Some(Self::PlaceInfo),
            Self::UnicornFlight | Self::TouchHand => Some(Self::UnicornControls),
            _ => None,
        }
    }

    /// Short explanation shown above the rows.
    pub fn notes(self) -> &'static [&'static str] {
        match self {
            Self::Workshop => &[
                "Choose who rides and their bike: weight and bike go into the physics and the trainer (from the next start).",
            ],
            Self::Bike(_) => &[
                "Bike type and setup choose the physics profile (differences capped); colours are only for the looks. From the next start.",
            ],
            Self::Riders => &[
                "Your local riders (kept in ocw.toml): weight, height, FTP. You ride as the one chosen in the Workshop.",
            ],
            Self::Character => &["Who you are on the road: a look only, never physics."],
            Self::CharacterBody => {
                &["Any shape; Match my weight picks the one your weight and height suggest."]
            }
            Self::Rider(_) => &["Changes apply from the next start (Restart)."],
            Self::OwnRider => {
                &["Others see this name. Enter on it, or a tap, rolls the dice for another one."]
            }
            Self::CharacterFace => &["Age shows on face, body, skin and hair."],
            Self::CharacterHair => &["Every style fits under every helmet."],
            Self::CharacterHairAge => &["By age: the hairline your age and body propose."],
            Self::CharacterFacialHair => {
                &["The colour follows your hair (greying too) or is its own."]
            }
            Self::CharacterMakeup => &["Make-up is a look only, off by default."],
            Self::CharacterPick(_) => &["Confirm keeps the focused one."],
            Self::Trainer => &[super::devices::TRAINER_NOTE],
            Self::Strava => &[
                "Only Strava recordings (S ... S) go to Strava, never whole rides; Automatic upload off: by hand on the ride's page.",
            ],
            Self::Audio => &[
                "Sounds are made by OCW itself; Enter on a volume plays a test sound. Output: the device (default = the system's).",
            ],
            Self::Controls | Self::Display => &[],
            Self::WorldHome => &[
                "The world you ride in: change it without restarting, its data and credits, the time of day and the weather.",
            ],
            Self::Worlds => &[
                "A ride starts at a place: search one, take a featured or recent place, or pick a point on the globe. The ride so far is saved.",
            ],
            Self::World(_) => &[
                "Ride: its first route, else a free ride. In a shared ride only the host changes the world.",
            ],
            Self::WorldRoutes(_) => &["Routes of this world. Choose one to ride it."],
            Self::WorldParts(_) => &[
                "Neighbouring packages: the roads continue into them. Start a free ride in one of them.",
            ],
            Self::WorldInfo => &["The world package ridden now and where its data comes from."],
            Self::WorldSun => &[
                "Today at your place in the world, in its local time (the date of the time machine).",
            ],
            Self::WorldSources => {
                &["The credits of the world's data. Enter shows the full notice."]
            }
            Self::WorldSource(_) => &[],
            Self::PlacesFeatured => &["Today's regions, a place in each to start from."],
            Self::PlacesRecent => &["The places you rode from last, newest first."],
            Self::PlacesNear => &["Places of the map around you, nearest first."],
            Self::PlaceInfo => &["Where you are on the map, its local time and the map's data."],
            Self::Weather => &[super::weather::MACHINE_NOTE],
            Self::WeatherPresets => &[],
            Self::WeatherCustom | Self::WeatherAir => &[super::weather::CUSTOM_NOTE],
            Self::WeatherReal => &[super::weather::REAL_NOTE],
            Self::Routes => &[
                "Routes of the loaded world package, the route library's, then yours (OCW Studio, GPX import). Choose one to ride it.",
            ],
            Self::Rides => &["Saved rides (FIT files), newest first, with their Strava state."],
            Self::GpxImport => &[
                "GPX files from the gpx folder of the OCW data folder and from Downloads, matched onto the roads of the loaded world package.",
            ],
            Self::GpxPreview => &[],
            Self::Voice => &[
                "My voice: who hears you - off at every ride start, M turns it on. I hear: whom you hear. Heard to 10 m, selected riders always. Shift+M: voices.",
            ],
            Self::VoiceDevices => &[
                "Microphone and speaker for voice chat; a missing device falls back to the default. Voices fade from 5 m to silence at 10 m.",
            ],
            Self::VoiceSelect => &[
                "Confirm selects a rider or takes them off. Your selection is remembered, also for riders not here now.",
            ],
            Self::VoiceParticipants => &[
                "Riders in the voice room: Confirm opens one (mute for you, volume, block). Blocked riders at the end.",
            ],
            Self::VoiceRider(_) => &[
                "Mute: for this ride. Volume and Block are remembered. Blocked: neither of you hears the other; they are not told.",
            ],
            Self::VoiceBlocked => &["Riders you blocked, here or not. Confirm unblocks one."],
            // Its status line says what to do (spec 7.1.14).
            Self::EchoTest => &[],
            Self::AudioVoice => &[
                "Voice volume (Enter plays a test sound). Echo test: your own Echo rider rides beside you and plays your microphone back, delayed.",
            ],
            Self::TimeMachine => &[
                "Date, time and speed of the world's clock (sun, light, season). Enter on Day: the calendar. Solo you set it; in a shared ride the host does.",
            ],
            // The grid needs the room (spec §14 Phase 9 S9a).
            Self::Calendar(_) => &[],
            Self::CalendarDates(_) => {
                &["Dates of the shown year at your place and altitude; the time of day stays."]
            }
            Self::Season => &[
                "Each season's day at your place and altitude: the date jumps there and the time of day stays, so sun and landscape always match.",
            ],
            Self::ViewDistance => &[
                "How far the world is drawn. Adjusted: shorter below the target, longer with room, up to the slider (Confirm: the preset's).",
            ],
            Self::Vr => &[
                "In a headset all ride information is on the bike computer on the bar. Desktop: --vr or the switch here; browser: Enter VR on the page.",
            ],
            Self::NaviScreens => &[
                "Status for 5 s after a crash (damage on), Climb from a climb's start to its top. N, or a tap on the navi: the next screen.",
            ],
            Self::NaviList => &[super::navi::LIST_NOTE],
            Self::NaviScreen(s) => super::navi::screen_note(s),
            Self::NaviFields(_) => &[super::navi::FIELDS_NOTE],
            Self::NaviPick(..) | Self::NaviPickGroup(..) => &[],
            Self::NaviReset => &[super::navi::RESET_NOTE],
            Self::Performance => &[
                "The graph shows the last frames (red: a stutter). A report saves the frame times with what happened in them, for a bug report.",
            ],
            Self::Photographer => &[
                "Yours: a person or a drone takes up to 5 photos of your ride. Others: hide their photographers, drones and flashes, for you only.",
            ],
            Self::Graphics => &[
                "Quality: Low and Medium draw fewer shadows, trees and houses for weaker GPUs, WebGL 2 and phones; auto chooses by GPU and device.",
            ],
            Self::WorldDetail => &[
                "Ground detail: stones, dirt, tufts and leaves beside and on the roads. Auto follows the quality; low and full override it.",
            ],
            Self::Folders => &[super::files::FOLDERS_NOTE],
            Self::FilesMove => &[super::files::MOVE_QUESTION],
            Self::FilesMigrate => &[super::files::MIGRATE_QUESTION],
            Self::Bots => &[
                "Each bot rides around its own average power in the range: random or evenly spread. From the next ride (R restarts).",
            ],
            Self::RidingAids => &[
                "Chaotic bots can cause crashes. The aids never steer, they only point and warn. Roundabout exit: the one a free ride takes when you press nothing.",
            ],
            Self::RiderList => {
                &["The unicorn: flying in unicorn mode. The dot: hurt, or the bike damaged."]
            }
            Self::EventRules => &[
                "The rules of the events you start; riders cannot change them until the event is over. Auto: by the kind of event (races: no riding aids).",
            ],
            Self::Workouts => &[
                "Structured workouts in ERG mode: yours from the workouts folder (.toml, .erg, .mrc), then the examples. % FTP targets use the rider's FTP.",
            ],
            // The generic note: `AccountInfo::note`.
            Self::Account => &[],
            Self::UnicornControls => &[
                "Touch: sides steer, top faster, bottom slower. Touch mode: menu rows a finger high.",
            ],
            Self::TouchHand => &[
                "Hand: where the menu and hide buttons sit. Haptics: a short buzz on a tap, where the browser can vibrate (Android).",
            ],
            Self::UnicornFlight => &[
                "Unicorn mode: cursor keys, + / -, gamepad; the mouse, two fingers on a touchpad or A / D / F / X look.",
            ],
            Self::Bindings => &[
                "One or two keys and a gamepad button per ride action. The menu's keys, the sticks, the triggers and the unicorn's flight keys stay fixed.",
            ],
            Self::BindGroup(_) => &[
                "Keys | pad button. Enter: new key or button (a taken one swaps). Left / Right: step.",
            ],
            Self::BindReset => &["Every key and button back to its default. Back keeps them."],
            Self::Hud => &[
                "The navigation map (bottom right): the map turns with you, the route in magenta, the next turn on top. N: on / off, Z: zoom.",
            ],
            Self::Accessibility => &[
                "Status colours always come with an icon and a word. Reduced motion: no camera shake, no flashing warnings.",
            ],
            Self::Camera => &[
                "Right stick: turn the camera around you, LB + stick: zoom, R3: reset (mouse: drag, wheel, middle click; keys: Shift + arrows, + / -, C).",
            ],
            Self::History => &[
                "Your rides (this rider profile), the totals by week and month and your personal bests. Kept on this device.",
            ],
            Self::HistoryRides => &["Newest first. Choose one for its details and power curve."],
            Self::HistoryRide(_) | Self::HistoryClimbs(_) | Self::HistoryRideFile(_) => &[],
            Self::HistoryWeeks | Self::HistoryMonths => &[],
            Self::HistoryBests => &[],
            Self::HistoryWaiting => &[
                "Recorded before Strava was set up, newest first. Choose one, then Strava upload on its page.",
            ],
            Self::StravaWaiting => &[],
            Self::TrustedKeys => &[super::trust::KEYS_NOTE],
            Self::TrustedKey(_) => &[super::trust::KEY_NOTE],
            Self::Devices => &[super::devices::NOTE],
            Self::Steering => &[super::steering::NOTE],
            Self::DeviceSearch => &[super::devices::SEARCH_NOTE],
            Self::Device(_) => &[super::devices::DEVICE_NOTE],
            Self::Bridge => &[super::devices::BRIDGE_NOTE],
            Self::Ant => &[super::devices::ANT_NOTE],
            Self::HeartRate => &[super::heart_rate::NOTE],
            Self::HeartRateScan => &[super::heart_rate::SCAN_NOTE],
            Self::HeartRateSensor(_) => &[super::heart_rate::SENSOR_NOTE],
            Self::AntDriver => &[super::devices::ANT_DRIVER_NOTE],
            Self::AntAccess => &[super::devices::ANT_ACCESS_NOTE],
            // Their text is the server's (`menu::open_rooms`).
            Self::OpenRooms | Self::OpenRoom(_) => &[],
            Self::PlacesMore | Self::PlaceCard | Self::PlaceRoutes => &[],
            Self::PlannedRides | Self::PlannedDays | Self::PlannedDay(_) | Self::PlannedRide(_) => {
                &[]
            }
            Self::Join => &[
                "Paste or type the link the host shares (ocw://HOST:PORT?cert=...). Your ride goes on until the shared one is ready.",
            ],
            Self::HostWorld => &[
                "Host a shared ride on this computer: others join with its link. First the world.",
            ],
            Self::HostRoute => &["The route, or a free ride on the world's roads."],
            Self::HostTime => {
                &["Real time, or a moment of the time machine (Left/Right step), a few days on."]
            }
            Self::HostWeather => &[
                "Simulated, real weather at the place, or a preset of the weather machine; and who may change time and weather.",
            ],
            Self::HostOptions => &[
                "Voice: voice chat on this ride (off: no voice server). Others may need UDP open in the firewall and a port forwarding on the router (README).",
            ],
            Self::HostSummary => &[
                "The server (and its voice server, if Voice is on) runs in this app on all addresses; you ride on it as the host.",
            ],
            Self::HostLink => &[],
            Self::HostGpx => &[],
            Self::Traffic => &[super::traffic::NOTE],
            Self::TrafficMore => &[super::traffic::MORE_NOTE],
            // The selection's lines come from `menu::regions::text`.
            Self::Regions | Self::RegionDownloads | Self::RegionDownload(_) | Self::OfflineArea => {
                &[]
            }
            Self::RegionLevel(_) => &["All: everything in the dropdown above."],
            Self::RegionReady => &["Today's worlds by name, each kept as a whole."],
        }
    }
}

/// A row label of at most this many characters fits in two lines.
pub const MAX_ROW_CHARS: usize = 48;

/// Shortens `s` to `max` characters (labels must fit the panel).
pub fn short_label(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max - 3).collect();
        t.push_str("...");
        t
    }
}

/// A row that only shows a value.
pub fn info_row(label: &str, value: Option<String>) -> Row {
    Row {
        label: label.into(),
        value,
        left: None,
        right: None,
        confirm: None,
    }
}

/// A row that opens `page`.
/// Graphics → World detail's value: the sky and the ground detail.
pub fn world_detail_summary(settings: &Settings) -> String {
    let v = |k| settings.get(k).map(|v| v.to_string()).unwrap_or_default();
    format!(
        "sky {}, ground {}",
        v("display.sky"),
        v("display.ground_detail")
    )
}

pub fn open_row(label: &str, value: Option<String>, page: Page) -> Row {
    Row {
        label: label.into(),
        value,
        left: None,
        right: None,
        confirm: Some(Activate::Open(page)),
    }
}

/// The Folders page (desktop; spec 3.2.4a): the OCW folder as the
/// setting `files.home` names it (the desktop's menu hooks show where it
/// really is, `menu::files::folder_rows`).
fn folder_rows(settings: &Settings) -> Vec<Row> {
    let v = settings
        .get("files.home")
        .map(|v| v.to_string())
        .unwrap_or_default();
    let v = v.trim().trim_matches('"');
    let default = v.is_empty() || v == "default";
    super::files::folder_rows(if default { "~/OCW" } else { v }, default)
}

/// A workout of the Workouts list.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkoutEntry {
    pub name: String,
    /// The duration: "45:00".
    pub detail: String,
    pub source: WorkoutSource,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkoutSource {
    /// A file of `<data dir>/ocw/workouts` (the desktop).
    File(std::path::PathBuf),
    /// A bundled example, by name.
    Example(String),
}

impl WorkoutSource {
    /// The console line that loads and starts it.
    pub fn line(&self) -> String {
        match self {
            Self::File(p) => format!("workout start \"{}\"", p.display()),
            Self::Example(name) => format!("workout start --example {name}"),
        }
    }
}

/// The bundled example workouts as list entries (both apps; the desktop
/// lists the user's files first).
pub fn example_workouts() -> Vec<WorkoutEntry> {
    crate::workout::EXAMPLES
        .iter()
        .filter_map(|(file, text)| {
            let w = ocw_sim::workout::Workout::parse_file(file, text).ok()?;
            Some(WorkoutEntry {
                name: w.name.clone(),
                detail: ocw_sim::workout::format_duration(w.duration_s()),
                source: WorkoutSource::Example(crate::workout::example_name(file).into()),
            })
        })
        .collect()
}

/// Ride → Workouts: the running workout (its step, Skip, Stop), then the
/// list; `now` is (name, "step 2/6").
pub fn workout_rows(now: Option<&(String, String)>, list: &[WorkoutEntry]) -> Vec<Row> {
    let mut out = Vec::new();
    if let Some((name, step)) = now {
        out.push(info_row(&short_label(name, 24), Some(step.clone())));
        out.push(Row {
            label: "Skip step".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command("workout skip".into())),
        });
        out.push(Row {
            label: "Stop workout".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Run("workout stop".into())),
        });
    }
    out.extend(list.iter().map(|w| Row {
        label: short_label(&w.name, 24),
        value: Some(match w.source {
            WorkoutSource::File(_) => w.detail.clone(),
            WorkoutSource::Example(_) => format!("{}, example", w.detail),
        }),
        left: None,
        right: None,
        confirm: Some(Activate::Run(w.source.line())),
    }));
    if out.is_empty() {
        out.push(info_row("No workouts found", Some("see README".into())));
    }
    out
}

/// What the top World page shows of the world ridden now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldHome {
    /// The world's name ("Liechtenstein", "Test route: Hills").
    pub name: String,
    /// Routes of the world (package and user routes).
    pub routes: usize,
    /// The app can switch worlds and list routes in the ride (the
    /// desktop; the browser rides the world of its page).
    pub switch: bool,
    /// God mode's row (spec §14 Phase 13A): its label, when the app has it.
    pub god: Option<&'static str>,
    /// The Traffic row's value (the master switch, `traffic.enabled`);
    /// `ocw_ui::menu` fills it in from the settings for both apps.
    pub traffic: Option<String>,
}

/// The rows of the top World page (spec §3.2.1): change world (or just
/// its name), routes, Time, Weather, Traffic, god mode – six rows, the
/// ten-foot rule (*About this world* is the first row of *Change world*
/// since Traffic came here, spec 3.4.2 Q1).
pub fn world_home_rows(
    home: &WorldHome,
    tm: &super::time::TimeMachineInfo,
    weather: &super::weather::WeatherState,
) -> Vec<Row> {
    let time = match (&tm.time, tm.mode_label.as_str()) {
        (Some(t), "real") if tm.speed == 1.0 && !tm.paused => t.clone(),
        (Some(t), m) => format!(
            "{t}, {}",
            if tm.paused || tm.speed != 1.0 {
                ocw_sky::clock::speed_label(tm.speed, tm.paused)
            } else {
                m.to_owned()
            }
        ),
        (None, _) => "-".into(),
    };
    let mut out = Vec::new();
    if home.switch {
        out.push(open_row(
            "Where to ride",
            Some(short_label(&home.name, 28)),
            Page::Worlds,
        ));
        out.push(open_row(
            "Routes",
            Some(home.routes.to_string()),
            Page::Routes,
        ));
    } else {
        out.push(info_row("World", Some(short_label(&home.name, 28))));
    }
    out.push(open_row("Time", Some(time), Page::TimeMachine));
    out.push(open_row("Weather", Some(weather.summary()), Page::Weather));
    // Traffic (spec 14 Phase 18; spec 3.4.2 Q1: a condition of the ride,
    // next to Time and Weather). The value is the master switch,
    // `traffic.enabled`.
    out.push(open_row("Traffic", home.traffic.clone(), Page::Traffic));
    if !home.switch {
        // World → Download worlds: the Regions page with the globe (spec
        // 4.7.4 R-2): here where the page has room (the desktop's is under
        // Change world, the ten-foot rule).
        out.push(open_row(
            DOWNLOAD_WORLDS,
            Some("Regions".into()),
            Page::Regions,
        ));
    }
    if let Some(label) = home.god {
        // God mode (spec §14 Phase 13A; the Ride page is full, the
        // ten-foot rule): fly over this world as a unicorn.
        out.push(Row {
            label: label.into(),
            value: Some("fly over it (G)".into()),
            left: None,
            right: None,
            confirm: Some(Activate::Run("god toggle".into())),
        });
    }
    out
}

/// The World menu's entry to the region downloads (the Regions page
/// with the globe, spec 4.7.4 R-2) in both apps.
pub const DOWNLOAD_WORLDS: &str = "Download worlds";

/// What Confirm does on a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activate {
    /// Run a console command line.
    Command(String),
    /// Ask first ("Change the ride?"), then run the line and close the menu.
    Ask(String),
    /// Open a page.
    Open(Page),
    /// Nothing: shown dimmed (not available yet, or not yours to change,
    /// spec §14 Phase 9, S5).
    Disabled,
    /// Run a console command line and close the menu (starting a workout:
    /// its panel shows at once).
    Run(String),
    /// Ask "Remove this key?" first, then run the line and go back
    /// (Settings → Account → Trusted world keys).
    AskForget(String),
    /// Ask "Delete this ride?" first (Cancel focused), then run the line
    /// and go back to the list of rides (the training history, spec 14
    /// Phase 7, 7A).
    AskDelete(String),
    /// Run a console line and go back one page (Devices → a device →
    /// Disconnect and forget: the device may leave the list).
    CommandBack(String),
    /// The same back two pages (a value chosen in a group of a list: the
    /// navi's fields, spec 3.2 H3).
    CommandBackTwo(String),
    /// Run a console command line, then open a page (the host wizard's
    /// steps).
    RunOpen(String, Page),
    /// Ask "Delete this region?" first (Cancel focused), then run the
    /// line and go back (World → Regions, spec 4.7.4 R-2).
    AskRegionDelete(String),
    /// Ask "Stop this download?" first (Cancel focused), then run the line
    /// and go back.
    AskRegionCancel(String),
}

/// The line of the Workshop page's *Character* row (4C *Dressing room*,
/// v7.96): the workshop's dressing room at its Character tab.
pub const DRESSING_ROOM_LINE: &str = "workshop.dress character";

/// One row of a page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    pub label: String,
    /// The current value, if the row has one.
    pub value: Option<String>,
    /// Command line for ← (one step down) and → (one step up).
    pub left: Option<String>,
    pub right: Option<String>,
    pub confirm: Option<Activate>,
}

impl Row {
    /// A row that runs a console line.
    pub fn action(label: &str, line: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command(line.into())),
        }
    }
}

/// A row for a registered setting: ← / → step it (`set KEY VALUE`);
/// Confirm toggles a switch or moves a choice on.
pub fn setting_row(settings: &Settings, key: &str, label: &str) -> Row {
    let d = def(key).expect("a registered setting");
    let v = settings.get(key).expect("registered");
    let set = |dir| format!("set {key} {}", d.step(&v, dir));
    let confirm = match d.kind {
        Kind::Bool | Kind::Choice(_) => Some(Activate::Command(set(1))),
        Kind::Int { .. } | Kind::Text | Kind::Keys | Kind::NaviScreens | Kind::NaviFields => None,
    };
    Row {
        label: label.into(),
        value: Some(v.to_string()),
        left: Some(set(-1)),
        right: Some(set(1)),
        confirm,
    }
}

/// The exit of a roundabout with no key pressed (spec 2.2.1 *Off the
/// roundabout*), its value in words.
fn roundabout_row(settings: &Settings) -> Row {
    let row = setting_row(settings, "ride.roundabout_exit", "Roundabout exit");
    let words = |v: String| RingExit::from_id(&v).map_or(v, |e| e.label().to_owned());
    Row {
        value: row.value.map(words),
        ..row
    }
}

/// The Bots row's value: "10, 50-400 W, random".
fn bots_summary(settings: &Settings) -> String {
    let get = |k: &str| {
        settings
            .get(k)
            .map_or_else(|_| "?".into(), |v| v.to_string())
    };
    format!(
        "{}, {}-{} W, {}",
        get("ride.bots"),
        get("bots.power_min"),
        get("bots.power_max"),
        get("bots.power_spread")
    )
}

/// The Bots and riding aids row's value: what is on ("chaotic bots,
/// warning, shake").
fn aids_summary(settings: &Settings) -> String {
    let on = |k: &str| settings.get(k).ok().and_then(|v| v.as_bool()) == Some(true);
    let names: Vec<&str> = [
        ("ride.chaotic_bots", "chaotic bots"),
        ("ride.proximity_cue", "arrow"),
        ("ride.hit_warning", "warning"),
        ("display.camera_shake", "shake"),
    ]
    .into_iter()
    .filter(|(k, _)| on(k))
    .map(|(_, n)| n)
    .collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

/// The Ride photographer row's value (spec 2.11 Q5): "on", "on, others
/// hidden", "off", "off, others hidden".
/// The VR page's row value: the bike computer's size (both apps).
/// The words of `vr.runtime` the menu steps through (`ocw_xr::runtime`;
/// a manifest path is set with `set vr.runtime PATH` or in the file).
pub const VR_RUNTIMES: [&str; 3] = ["system", "wivrn", "monado"];

/// VR → VR runtime: ← / → and Confirm step system → wivrn → monado; a
/// manifest path shows as "file NAME" and steps to the words.
fn vr_runtime_row(settings: &Settings) -> Row {
    let v = settings
        .get("vr.runtime")
        .map_or_else(|_| "system".into(), |v| v.to_string());
    let word = v.trim().to_ascii_lowercase();
    let at = VR_RUNTIMES.iter().position(|w| *w == word);
    let step = |dir: i32| {
        let n = VR_RUNTIMES.len() as i32;
        let next = match at {
            Some(i) => (i as i32 + dir).rem_euclid(n),
            None if dir > 0 => 0,
            None => n - 1,
        };
        format!("set vr.runtime {}", VR_RUNTIMES[next as usize])
    };
    let value = match at {
        Some(i) => VR_RUNTIMES[i].to_string(),
        None => {
            let name = v.rsplit(['/', '\\']).next().unwrap_or(&v);
            format!("file {name}")
        }
    };
    Row {
        label: "VR runtime (next start)".into(),
        value: Some(value),
        left: Some(step(-1)),
        right: Some(step(1)),
        confirm: Some(Activate::Command(step(1))),
    }
}

fn vr_summary(settings: &Settings) -> String {
    let size = settings
        .get("vr.computer_size")
        .ok()
        .map_or("275".into(), |v| v.to_string());
    format!("computer {size} %")
}

fn photographer_summary(settings: &Settings) -> String {
    let on = |k: &str| settings.get(k).ok().and_then(|v| v.as_bool()) != Some(false);
    let own = if on("photographer.enabled") {
        "on"
    } else {
        "off"
    };
    if on("photographer.others") {
        own.into()
    } else {
        format!("{own}, others hidden")
    }
}

/// The Camera row's value (spec 3.2.6 C4): "chase, reset after 20s",
/// "chase, no auto reset" (`never`).
fn camera_summary(settings: &Settings) -> String {
    let get = |k: &str, d: &str| {
        settings
            .get(k)
            .map_or_else(|_| d.to_string(), |v| v.to_string())
    };
    let reset = match get("controls.camera_reset_after", "never").as_str() {
        "never" => "no auto reset".to_string(),
        after => format!("reset after {after}"),
    };
    let mut s = format!("{}, {reset}", get("display.camera", "chase"));
    if get("controls.camera_stick", "orbit") == "off" {
        s.push_str(", stick off");
    }
    s
}

/// The Accessibility row's value: what is on ("125 %, colour-safe").
/// The HUD row's value: "on", "on, no map", "off".
fn hud_summary(settings: &Settings) -> String {
    let on = |k: &str| settings.get(k).is_ok_and(|v| v.to_string() == "on");
    match (on("display.hud"), on("display.map")) {
        (false, _) => "off".into(),
        (true, true) => "on".into(),
        (true, false) => "on, no map".into(),
    }
}

fn access_summary(settings: &Settings) -> String {
    let get = |k: &str| settings.get(k).map(|v| v.to_string()).unwrap_or_default();
    let mut out = Vec::new();
    if get("display.ui_scale") != "100" {
        out.push(format!("{} %", get("display.ui_scale")));
    }
    if get("display.palette") != "standard" {
        out.push(get("display.palette"));
    }
    if get("display.high_contrast") == "on" {
        out.push("contrast".into());
    }
    if get("display.reduced_motion") == "on" {
        out.push("less motion".into());
    }
    if out.is_empty() {
        "standard".into()
    } else {
        out.join(", ")
    }
}

/// The Input mapping row's value: "defaults", "3 changed", "2 conflicts".
pub fn bindings_summary(settings: &Settings, desktop: bool) -> String {
    let b = crate::bindings::Bindings::from_settings(settings);
    let n = b.conflicts(desktop).len();
    match n {
        0 if b.is_default() => "defaults".into(),
        0 => format!("{} changed", b.changed().len()),
        1 => "1 conflict".into(),
        n => format!("{n} conflicts"),
    }
}

/// The rows of the Input mapping pages (spec 3.2.5, 3.2.1 M9): the
/// groups, the pad's Confirm button and reset; a group's actions, each
/// "keys | button" – ← / → step the (first) key, Confirm waits for the
/// new key or button (`bind --capture ID`, the swap rule of
/// `Bindings::assign`); `desktop`: the platform has the desktop's actions
/// (the browser leaves those out).
pub fn binding_rows(page: Page, settings: &Settings, desktop: bool) -> Vec<Row> {
    use crate::bindings::{
        ACTIONS, Bindings, Device, Group, KEY_CHOICES, key_label, pad_label, step_choice,
    };
    let b = Bindings::from_settings(settings);
    let conflicts = b.conflicts(desktop);
    match page {
        Page::Bindings => {
            let mut out: Vec<Row> = Group::ALL
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let n = conflicts
                        .iter()
                        .filter(|c| c.action.def().group == *g)
                        .count();
                    let actions = ACTIONS
                        .iter()
                        .filter(|d| d.group == *g && (desktop || !d.desktop_only))
                        .count();
                    open_row(
                        g.label(),
                        Some(match n {
                            0 => format!("{actions} actions"),
                            1 => "1 conflict".into(),
                            n => format!("{n} conflicts"),
                        }),
                        Page::BindGroup(i),
                    )
                })
                .collect();
            out.push(setting_row(
                settings,
                "controls.pad_confirm",
                "Pad Confirm button",
            ));
            out.push(open_row(
                "Reset to defaults",
                Some(if b.is_default() {
                    "nothing changed".into()
                } else {
                    "changed".into()
                }),
                Page::BindReset,
            ));
            out
        }
        Page::BindGroup(g) => {
            let Some(group) = Group::ALL.get(g) else {
                return Vec::new();
            };
            ACTIONS
                .iter()
                .filter(|d| d.group == *group && (desktop || !d.desktop_only))
                .map(|d| {
                    let key = b.key(d.action);
                    let first = b.first_key(d.action);
                    let pad = b.pad(d.action);
                    let marked = |dev| {
                        if conflicts
                            .iter()
                            .any(|c| c.action == d.action && c.device == dev)
                        {
                            " (!)"
                        } else {
                            ""
                        }
                    };
                    let set =
                        |dir| format!("set keys.{} {}", d.id, step_choice(KEY_CHOICES, first, dir));
                    Row {
                        label: d.label.into(),
                        value: Some(format!(
                            "{}{} | {}{}",
                            key_label(key),
                            marked(Device::Key),
                            pad_label(pad),
                            marked(Device::Pad)
                        )),
                        left: Some(set(-1)),
                        right: Some(set(1)),
                        confirm: Some(Activate::Command(format!("bind --capture {}", d.id))),
                    }
                })
                .collect()
        }
        Page::BindReset => vec![Row::action("Reset all keys and buttons", "bind --reset")],
        _ => Vec::new(),
    }
}

/// A rider edit command line: `riders.edit "NAME" ARGS`.
/// The rows of [`Page::OwnRider`] for the rider `r`. Confirm on the name
/// rolls the dice for another one that none of `riders` has.
pub fn own_rider_rows(r: &crate::riders::Rider, riders: &Riders) -> Vec<Row> {
    use ocw_core::name::dice;
    let own = |args: String| format!("riders.own {args}");
    // On from the name the dice gave last.
    let from = (1000..1400)
        .find(|k| dice(*k) == r.name)
        .map_or(1000, |k| k + 1);
    let name = (from..)
        .map(dice)
        .find(|n| *n != r.name && riders.find(n).is_none());
    let (hmin, hmax) = crate::riders::HEIGHT_RANGE_CM;
    vec![
        Row {
            label: "Name".into(),
            value: Some(r.name.clone()),
            left: None,
            right: None,
            confirm: name.map(|n| Activate::Command(own(format!("--rename \"{n}\"")))),
        },
        number_row("Height", r.height_cm, "cm", (1.0, 175.0, hmin, hmax), |v| {
            own(format!("--height {v}"))
        }),
        number_row(
            "Weight",
            Some(r.weight_kg),
            "kg",
            (
                1.0,
                75.0,
                ocw_core::MIN_RIDER_WEIGHT_KG,
                ocw_core::MAX_RIDER_WEIGHT_KG,
            ),
            |v| own(format!("--weight {v}")),
        ),
    ]
}

fn edit(name: &str, args: &str) -> String {
    format!("riders.edit \"{name}\" {args}")
}

/// A number field of the rider editor: ← / → by `step` within the range;
/// unset, they start from `start`.
fn number_row(
    label: &str,
    value: Option<f64>,
    unit: &str,
    (step, start, min, max): (f64, f64, f64, f64),
    line: impl Fn(f64) -> String,
) -> Row {
    let base = value.unwrap_or(start);
    let to = |dir: f64| {
        let v = if value.is_none() {
            base
        } else {
            (base + dir * step).clamp(min, max)
        };
        line((v * 10.0).round() / 10.0)
    };
    Row {
        label: label.into(),
        value: Some(value.map_or("-".into(), |v| {
            format!("{} {unit}", (v * 10.0).round() / 10.0)
        })),
        left: Some(to(-1.0)),
        right: Some(to(1.0)),
        confirm: None,
    }
}

/// One step through `items` from `current` (wrapping).
fn cycle<T: Copy + PartialEq>(items: &[T], current: T, dir: isize) -> T {
    let at = items.iter().position(|x| *x == current).unwrap_or(0) as isize;
    items[(at + dir).rem_euclid(items.len() as isize) as usize]
}

/// A row whose ← / → run `line(previous)` / `line(next)`.
fn choice_row(label: &str, value: String, left: String, right: String) -> Row {
    Row {
        label: label.into(),
        value: Some(value),
        left: Some(left.clone()),
        right: Some(right.clone()),
        confirm: Some(Activate::Command(right)),
    }
}

/// The Bike page of a rider (spec §2.5, §3.2.1 Workshop → Bike): the
/// bike (one of the curated physics profiles, grouped by bike type:
/// "Road - aero"), the profile's numbers, then the cosmetic colours and
/// kit; each change is a `riders.edit` line. Six rows (ten-foot limit).
fn bike_rows(r: &crate::riders::Rider) -> Vec<Row> {
    use ocw_core::{KitPattern, ProfileId, bike::palette_step};
    let n = &r.name;
    let bike = r.bike();
    let look = r.look();
    let bike_line = |p: ProfileId| edit(n, &format!("--bike {}", p.id()));
    let p = bike.profile();
    let colour = |label: &str, flag: &str, c: ocw_core::Rgb| {
        let line = |dir| edit(n, &format!("--{flag} {}", palette_step(c, dir)));
        choice_row(label, c.to_string(), line(-1), line(1))
    };
    let kit_line = |k: KitPattern| edit(n, &format!("--kit {}", k.id()));
    vec![
        choice_row(
            "Bike",
            bike.name().into(),
            bike_line(cycle(&ProfileId::ALL, bike, -1)),
            bike_line(cycle(&ProfileId::ALL, bike, 1)),
        ),
        // Shown separately: cosmetic choices never change it (§2.5).
        Row {
            label: "Physics".into(),
            value: Some(format!(
                "{} kg bike, CdA {:.3}, Crr {:.4}",
                p.bike_mass_kg, p.cda_m2, p.crr
            )),
            left: None,
            right: None,
            confirm: None,
        },
        colour("Frame colour", "frame-color", look.frame),
        colour("Jersey colour", "jersey-color", look.jersey),
        colour("Helmet colour", "helmet-color", look.helmet),
        choice_row(
            "Kit",
            look.pattern.id().into(),
            kit_line(cycle(&KitPattern::ALL, look.pattern, -1)),
            kit_line(cycle(&KitPattern::ALL, look.pattern, 1)),
        ),
    ]
}

/// The output devices as the audio engine sees them, for the Audio page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDevices {
    /// Output device names.
    pub names: Vec<String>,
    /// The device playing now.
    pub current: Option<String>,
    /// The saved device is missing; the default plays.
    pub fell_back: bool,
}

/// Longest device name shown on the Audio page (ten-foot UI); longer
/// ones are cut with "...".
const MAX_DEVICE_LABEL: usize = 16;

fn short(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        name.to_string()
    } else {
        let cut: String = name.chars().take(max - 3).collect();
        format!("{}...", cut.trim_end())
    }
}

/// The Audio page (spec §3.2.1 M5): the volumes (Enter plays a test sound
/// on that bus) – master, effects, the other riders, voice; music joins
/// when there is music (seven items per page) –, mute, and the output
/// device (← / → step through "default" and the devices; a saved device
/// that is missing stays in the list, marked).
pub fn audio_rows(settings: &Settings, devices: &AudioDevices) -> Vec<Row> {
    let volume = |key: &str, label: &str, test: &str| Row {
        confirm: Some(Activate::Command(format!("audio.play {test}"))),
        ..setting_row(settings, key, label)
    };
    let saved = settings
        .get("audio.output")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "default".into());
    let is_default = saved.eq_ignore_ascii_case("default");
    let same = |d: &String| d.trim().eq_ignore_ascii_case(saved.trim());
    let listed = devices.names.iter().any(same);
    let mut options = vec!["default".to_string()];
    if !is_default && !listed {
        options.push(saved.clone());
    }
    options.extend(devices.names.iter().cloned());
    let at = options.iter().position(same).unwrap_or(0);
    let pick = |dir: isize| {
        let n = options.len() as isize;
        let o = &options[(at as isize + dir).rem_euclid(n) as usize];
        format!("set audio.output \"{o}\"")
    };
    // Short values: the row has room for about 16 characters (ten-foot
    // UI); `audio.status` and `audio.devices` show the full names.
    let value = if is_default {
        match &devices.current {
            Some(_) => "default".into(),
            None => "default (none)".into(),
        }
    } else if !listed || devices.fell_back {
        format!("{} (gone)", short(&saved, MAX_DEVICE_LABEL - 7))
    } else {
        short(&saved, MAX_DEVICE_LABEL)
    };
    vec![
        volume("audio.master", "Master volume", "test"),
        volume("audio.effects", "Effects (bike, wind)", "test-effects"),
        volume("audio.others", "Other riders", "test-others"),
        // Voice chat (spec 7; the Settings page's Voice item until
        // Traffic took its place, spec 14 Phase 18); the voice volume and
        // the echo test are under its Devices and options.
        open_row("Voice", None, Page::Voice),
        setting_row(settings, "audio.mute", "Mute"),
        Row {
            label: "Output".into(),
            value: Some(value),
            left: Some(pick(-1)),
            right: Some(pick(1)),
            confirm: Some(Activate::Command(pick(1))),
        },
    ]
}

/// The rows of `page`.
pub fn rows(page: Page, settings: &Settings, riders: &Riders) -> Vec<Row> {
    match page {
        // Without the engine's device list (the menu passes it, see
        // `audio_rows`).
        Page::Audio => audio_rows(settings, &AudioDevices::default()),
        Page::Controls => vec![
            setting_row(settings, "controls.autodrive", "Autodrive at the start"),
            // The input mapping (spec 3.2.5) and the unicorn's controls
            // have their own pages (the ten-foot rule: six rows).
            open_row(
                "Input mapping",
                Some(bindings_summary(settings, true)),
                Page::Bindings,
            ),
            open_row(
                "Touch and unicorn",
                Some(format!(
                    "touch {}, {}",
                    settings
                        .get("controls.touch_steer")
                        .map_or_else(|_| "auto".into(), |v| v.to_string()),
                    settings
                        .get("controls.god_flight")
                        .map_or_else(|_| "plane".into(), |v| v.to_string()),
                )),
                Page::UnicornControls,
            ),
            // Collisions and damage (spec §14 Phase 12A, 12E; the user,
            // 2026-11-19: damage in the Settings section, beside
            // collisions, which it needs).
            setting_row(settings, "ride.collisions", "Collisions"),
            setting_row(settings, "ride.damage", "Damage"),
            // The bots and the aids have their own page (the ten-foot
            // rule: six rows).
            Row {
                label: "Bots and riding aids".into(),
                value: Some(aids_summary(settings)),
                left: None,
                right: None,
                confirm: Some(Activate::Open(Page::RidingAids)),
            },
        ],
        Page::UnicornControls => vec![
            setting_row(settings, "controls.touch", "Touch mode"),
            setting_row(settings, "controls.touch_steer", "Touch steering"),
            setting_row(settings, "controls.touch_zones", "Touch zones"),
            setting_row(settings, "controls.touch_controls", "Touch controls"),
            open_row(
                "Hand and haptics",
                Some(format!(
                    "{}, haptics {}",
                    settings
                        .get("controls.touch_hand")
                        .map_or_else(|_| "right".into(), |v| v.to_string()),
                    settings
                        .get("controls.haptics")
                        .map_or_else(|_| "on".into(), |v| v.to_string()),
                )),
                Page::TouchHand,
            ),
            open_row(
                "Unicorn mode",
                Some(format!(
                    "{}, invert Y {}",
                    settings
                        .get("controls.god_flight")
                        .map_or_else(|_| "plane".into(), |v| v.to_string()),
                    settings
                        .get("controls.invert_y")
                        .map_or_else(|_| "off".into(), |v| v.to_string()),
                )),
                Page::UnicornFlight,
            ),
        ],
        Page::TouchHand => vec![
            setting_row(settings, "controls.touch_hand", "Handedness"),
            setting_row(settings, "controls.haptics", "Haptics"),
        ],
        Page::UnicornFlight => vec![
            setting_row(settings, "controls.invert_y", "Unicorn: invert Y"),
            setting_row(settings, "controls.god_flight", "Unicorn: flight"),
            setting_row(settings, "controls.touchpad_look", "Touchpad look"),
            setting_row(settings, "controls.touchpad_reverse", "Touchpad: reverse"),
        ],
        Page::Bindings | Page::BindGroup(_) | Page::BindReset => binding_rows(page, settings, true),
        Page::Hud => vec![
            setting_row(settings, "display.hud", "HUD"),
            setting_row(settings, "display.map", "Navi"),
            open_row(
                "Navi screens",
                Some(super::navi::summary(settings)),
                Page::NaviScreens,
            ),
            setting_row(settings, "display.gps", "GPS line"),
            setting_row(settings, "display.hud_details", "HUD details (debug)"),
            // VR (spec 14 Phase 11): in a headset the HUD is the bike
            // computer on the bar.
            open_row("VR headset", Some(vr_summary(settings)), Page::Vr),
        ],
        Page::NaviScreens
        | Page::NaviList
        | Page::NaviScreen(_)
        | Page::NaviFields(_)
        | Page::NaviPick(..)
        | Page::NaviPickGroup(..)
        | Page::NaviReset => super::navi::rows(page, settings),
        Page::Vr => vec![
            setting_row(settings, "vr.enabled", "VR headset (next start)"),
            vr_runtime_row(settings),
            setting_row(settings, "vr.mirror", "VR mirror"),
            setting_row(settings, "vr.computer_size", "Bike computer size"),
            setting_row(settings, "vr.computer_tilt", "Bike computer tilt"),
        ],
        Page::Camera => vec![
            setting_row(settings, "display.camera", "Perspective"),
            setting_row(settings, "controls.camera_stick", "Right stick"),
            setting_row(
                settings,
                "controls.camera_reset_after",
                "Reset camera view after",
            ),
            setting_row(settings, "controls.camera_sensitivity", "Stick speed (%)"),
            setting_row(settings, "controls.invert_y", "Invert Y"),
        ],
        Page::Accessibility => vec![
            setting_row(settings, "display.ui_scale", "HUD size (%)"),
            setting_row(settings, "display.palette", "Status colours"),
            setting_row(settings, "display.high_contrast", "High-contrast HUD"),
            setting_row(settings, "display.reduced_motion", "Reduced motion"),
            setting_row(settings, "display.camera_shake", "Camera shake"),
            // The 3-second preview of a photo just saved (the Display
            // page is full; a HUD option like the others here).
            setting_row(settings, "display.photo_preview", "Photo preview"),
            // The voice status panel (spec 7.1.13): off / compact / full.
            setting_row(settings, "display.voice_hud", "Voice status"),
            // The line when a subscribed ride's room opens (spec 3.2.8).
            setting_row(settings, "display.ride_messages", "Planned ride messages"),
        ],
        // From the training history (`menu::history`).
        Page::History
        | Page::HistoryRides
        | Page::HistoryRide(_)
        | Page::HistoryClimbs(_)
        | Page::HistoryRideFile(_)
        | Page::HistoryWeeks
        | Page::HistoryMonths
        | Page::HistoryBests
        | Page::HistoryWaiting
        | Page::StravaWaiting => Vec::new(),
        // From the trusted world keys (`menu::trust`).
        Page::TrustedKeys | Page::TrustedKey(_) => Vec::new(),
        // From the app's devices (`menu::devices`).
        Page::Devices
        | Page::Steering
        | Page::DeviceSearch
        | Page::Device(_)
        | Page::Bridge
        | Page::Ant
        | Page::AntDriver
        | Page::AntAccess
        | Page::HeartRate
        | Page::HeartRateScan
        | Page::HeartRateSensor(_) => Vec::new(),
        // From the join state (`menu::join`) and the host wizard (`host`).
        // The open rooms (`menu::open_rooms`).
        Page::Join
        | Page::OpenRooms
        | Page::OpenRoom(_)
        | Page::PlacesMore
        | Page::PlaceCard
        | Page::PlaceRoutes
        | Page::PlannedRides
        | Page::PlannedDays
        | Page::PlannedDay(_)
        | Page::PlannedRide(_)
        | Page::HostWorld
        | Page::HostRoute
        | Page::HostTime
        | Page::HostWeather
        | Page::HostOptions
        | Page::HostSummary
        | Page::HostLink
        // The GPX import of Host a ride (`gpx_host`).
        | Page::HostGpx
        // The OCW folder's questions (`menu::files`, the app's folders).
        | Page::FilesMove
        | Page::FilesMigrate => Vec::new(),
        // World → Traffic (`menu::traffic`; the app passes the session).
        // World → Regions (`menu::regions`; the app passes the index and
        // its downloads).
        Page::Regions
        | Page::RegionLevel(_)
        | Page::RegionReady
        | Page::RegionDownloads
        | Page::RegionDownload(_)
        | Page::OfflineArea => Vec::new(),
        Page::Traffic | Page::TrafficMore => super::traffic::rows(
            page,
            settings,
            &super::traffic::TrafficMenuInfo::alone(super::model::Platform::Desktop),
        ),
        // The organiser's rules (spec §14 Phase 12 K6): six rows.
        Page::EventRules => vec![
            setting_row(settings, "event.collisions", "Collisions"),
            setting_row(settings, "event.damage", "Damage"),
            setting_row(settings, "event.aids", "Riding aids allowed"),
            setting_row(settings, "event.chaotic_bots", "Chaotic bots"),
            setting_row(settings, "event.neutral_service", "Neutral service"),
            setting_row(settings, "event.dnf_injured", "DNF when badly injured"),
        ],
        Page::Folders => folder_rows(settings),
        Page::Bots => vec![
            setting_row(settings, "ride.bots", "Number of bots"),
            setting_row(settings, "bots.power_min", "Lowest power (W)"),
            setting_row(settings, "bots.power_max", "Highest power (W)"),
            setting_row(settings, "bots.power_spread", "Power spread"),
        ],
        Page::RidingAids => vec![
            open_row("Bots", Some(bots_summary(settings)), Page::Bots),
            setting_row(settings, "ride.chaotic_bots", "Chaotic bots"),
            setting_row(settings, "ride.proximity_cue", "Proximity arrow and bell"),
            setting_row(settings, "ride.hit_warning", "Last-moment warning"),
            setting_row(settings, "display.camera_shake", "Camera shake"),
            roundabout_row(settings),
        ],
        // From the session (`rider_list`).
        Page::RiderList => Vec::new(),
        // From the app's sign-in state (`crate::account::rows`).
        Page::Account => crate::account::rows(&crate::account::AccountInfo::default(), true),
        Page::Trainer => vec![
            setting_row(settings, "trainer.difficulty", "Difficulty (%)"),
            setting_row(
                settings,
                "trainer.virtual_power",
                "Virtual trainer power (W)",
            ),
            // A speed sensor's speed (spec 14 Phase 17, 17E).
            setting_row(settings, "trainer.wheel_mm", "Wheel circumference (mm)"),
            // The trainer itself, its sensors and the bridge come first,
            // from the app's devices (`menu::devices::page_rows`).
        ],
        Page::Strava => vec![
            // The simple way, for every rider (spec §2.8.1 *Simple
            // upload*): a ride's page has the upload in the browser. The
            // rows below are the advanced way (an own API app).
            open_row(
                "Upload in your browser",
                Some("no API app needed".into()),
                Page::HistoryRides,
            ),
            // Only the Strava recordings (S ... S) go to Strava, never
            // whole rides (spec 2.8.1 Q6): automatically, or by hand.
            setting_row(settings, "strava.auto_upload", "Automatic upload"),
            Row::action("Status", "strava.status"),
            Row::action("Link account", "strava.connect"),
            // Uploads the recordings not on Strava yet and retries the
            // failed ones (a ride's page retries its own too).
            Row::action("Upload now", "strava.sync --retry"),
            Row::action("Unlink", "strava.disconnect"),
        ],
        Page::Display => vec![
            // The HUD, the navigation map, the GPS line (the ten-foot
            // rule: six rows).
            open_row("HUD", Some(hud_summary(settings)), Page::Hud),
            setting_row(settings, "display.units", "Units"),
            // Its own page (spec 3.2.6 C4: the right stick's settings; the
            // ten-foot rule: six rows).
            open_row("Camera", Some(camera_summary(settings)), Page::Camera),
            // Traffic moved to World → Traffic (spec 3.4.2 Q1).
            // M9.
            open_row(
                "Accessibility",
                Some(access_summary(settings)),
                Page::Accessibility,
            ),
            // The quality preset has its own page (spec §14 Phase 10 B7;
            // the ten-foot rule: six rows), with fullscreen and the sky.
            Row {
                label: "Graphics".into(),
                value: settings.get("display.quality").ok().map(|v| v.to_string()),
                left: None,
                right: None,
                confirm: Some(Activate::Open(Page::Graphics)),
            },
            // The colours of the ride (spec 11.4.5), a slider: Left and
            // Right. Performance moved to Graphics for it (six rows).
            Row {
                value: settings
                    .get("display.vivid_color_mode")
                    .ok()
                    .map(|v| format!("{v} %")),
                ..setting_row(settings, "display.vivid_color_mode", "Vivid color mode")
            },
        ],
        Page::Performance => vec![
            setting_row(settings, "display.fps", "FPS counter"),
            setting_row(settings, "display.perf_graph", "Performance graph"),
            Row::action("Save performance report", "perf report"),
        ],
        Page::Graphics => vec![
            setting_row(settings, "display.quality", "Quality"),
            // Spec §14 Phase 10, 10G: its own page (four rows).
            open_row(
                "Render distance",
                Some(crate::view_distance::summary(settings)),
                Page::ViewDistance,
            ),
            // The sky and the ground detail (spec 4.6.2 Q1): their own
            // page, the ten-foot rule: six rows.
            open_row(
                "World detail",
                Some(world_detail_summary(settings)),
                Page::WorldDetail,
            ),
            // Spec 11.4.2 Q6 (c): the FPS counter, the graph and the report.
            open_row(
                "Performance",
                settings
                    .get("display.perf_graph")
                    .ok()
                    .map(|v| format!("graph {v}")),
                Page::Performance,
            ),
            setting_row(settings, "display.fullscreen", "Fullscreen (next start)"),
            // The ride photographer (spec 2.11): its own page with the
            // other riders' photographers (Q5; the ten-foot rule: six rows).
            open_row(
                "Ride photographer",
                Some(photographer_summary(settings)),
                Page::Photographer,
            ),
        ],
        Page::Photographer => vec![
            setting_row(settings, "photographer.enabled", "My photographer"),
            setting_row(
                settings,
                "photographer.others",
                "Other riders' photographers",
            ),
        ],
        // The app's shared UI fills in the preset and what runs now
        // (`ocw_ui::view_distance`).
        Page::ViewDistance => {
            crate::view_distance::rows(settings, &crate::view_distance::ViewInfo::default())
        }
        Page::WorldDetail => vec![
            setting_row(settings, "display.sky", "Sky"),
            setting_row(settings, "display.ground_detail", "Ground detail"),
            setting_row(settings, "display.night_brightness", "Night brightness (%)"),
        ],
        Page::Riders => {
            let mut out: Vec<Row> = riders
                .riders
                .iter()
                .enumerate()
                .map(|(i, r)| Row {
                    label: r.name.clone(),
                    value: Some(r.summary()),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Open(Page::Rider(i))),
                })
                .collect();
            out.push(Row::action(
                "Add a rider",
                format!("riders.add \"{}\"", riders.new_name()),
            ));
            out
        }
        Page::Rider(i) => {
            let Some(r) = riders.riders.get(i) else {
                return Vec::new();
            };
            let n = &r.name;
            let (hmin, hmax) = crate::riders::HEIGHT_RANGE_CM;
            let (fmin, fmax) = crate::riders::FTP_RANGE_W;
            vec![
                // The name (spec §14 Phase 4, 4N N1): typed with
                // `riders.edit NAME --rename NEW`; Confirm rolls the dice
                // for a made-up one. A name from before the 4N rules is
                // marked: servers show such a rider as "Rider NNNN".
                Row {
                    label: "Name".into(),
                    value: Some(if ocw_core::name::check(n).is_ok() {
                        n.clone()
                    } else {
                        format!("{n} (rename before a shared ride)")
                    }),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command(edit(
                        n,
                        &format!("--rename \"{}\"", riders.dice_name(i)),
                    ))),
                },
                number_row(
                    "Weight",
                    Some(r.weight_kg),
                    "kg",
                    (
                        1.0,
                        75.0,
                        ocw_core::MIN_RIDER_WEIGHT_KG,
                        ocw_core::MAX_RIDER_WEIGHT_KG,
                    ),
                    |v| edit(n, &format!("--weight {v}")),
                ),
                number_row("Height", r.height_cm, "cm", (1.0, 175.0, hmin, hmax), |v| {
                    edit(n, &format!("--height {v}"))
                }),
                number_row(
                    "FTP",
                    r.ftp_w.map(f64::from),
                    "W",
                    (5.0, 200.0, f64::from(fmin), f64::from(fmax)),
                    |v| edit(n, &format!("--ftp {v}")),
                ),
                Row::action("Ride as this rider", format!("riders.select \"{n}\"")),
                Row::action("Delete this rider", format!("riders.remove \"{n}\"")),
            ]
        }
        Page::Bike(i) => {
            let Some(r) = riders.riders.get(i) else {
                return Vec::new();
            };
            bike_rows(r)
        }
        // The menu fills it in ([`own_rider_rows`]).
        Page::OwnRider => Vec::new(),
        // From the ride catalog (`ride::pages::rows`, `ride::world::rows`).
        Page::WorldHome
        | Page::Worlds
        | Page::World(_)
        | Page::WorldRoutes(_)
        | Page::WorldParts(_)
        | Page::WorldInfo
        | Page::WorldSun
        | Page::WorldSources
        | Page::WorldSource(_)
        | Page::PlacesFeatured
        | Page::PlacesRecent
        | Page::PlacesNear
        | Page::PlaceInfo
        | Page::Routes
        | Page::Rides
        | Page::GpxImport
        | Page::GpxPreview
        | Page::Workouts => Vec::new(),
        // From the voice state (`voice::page::rows`).
        Page::Voice
        | Page::VoiceDevices
        | Page::VoiceParticipants
        | Page::VoiceRider(_)
        | Page::VoiceBlocked
        | Page::VoiceSelect
        | Page::AudioVoice
        | Page::EchoTest => Vec::new(),
        // From the world clock (`timemachine::rows`).
        Page::TimeMachine | Page::Calendar(_) | Page::CalendarDates(_) | Page::Season => Vec::new(),
        // From the session weather (`weather::rows`).
        Page::Weather
        | Page::WeatherPresets
        | Page::WeatherCustom
        | Page::WeatherAir
        | Page::WeatherReal => Vec::new(),
        Page::Workshop => {
            let mut out: Vec<Row> = riders
                .riders
                .iter()
                .map(|r| Row {
                    label: r.name.clone(),
                    value: Some(if riders.is_active(&r.name) {
                        format!("{} - riding", r.summary())
                    } else {
                        r.summary()
                    }),
                    left: None,
                    right: None,
                    confirm: Some(Activate::Command(format!("riders.select \"{}\"", r.name))),
                })
                .collect();
            if out.is_empty() {
                let d = crate::riders::Rider::default();
                out.push(Row {
                    label: d.name.clone(),
                    value: Some(format!("{} - riding (default)", d.summary())),
                    left: None,
                    right: None,
                    confirm: None,
                });
            }
            // The bike of the rider who rides next.
            let active = riders.active();
            out.push(Row {
                label: "Bike".into(),
                value: Some(if riders.riders.is_empty() {
                    format!("{} (add a rider to change it)", active.bike().name())
                } else {
                    active.bike_summary()
                }),
                left: None,
                right: None,
                confirm: riders
                    .find(&active.name)
                    .filter(|_| !riders.riders.is_empty())
                    .map(|i| Activate::Open(Page::Bike(i))),
            });
            // The character of the rider who rides next (spec §14 Phase 4,
            // 4N N10): body, face and age, hair, facial hair – edited in
            // the dressing room's Character tab since v7.96 (4C *Dressing
            // room*: one place for the rider's look; the menu closes).
            out.push(Row {
                label: "Character".into(),
                value: Some(format!("{} - dressing room", active.character().summary())),
                left: None,
                right: None,
                confirm: Some(Activate::Run(DRESSING_ROOM_LINE.into())),
            });
            out.push(Row {
                label: "Edit riders".into(),
                value: None,
                left: None,
                right: None,
                confirm: Some(Activate::Open(Page::Riders)),
            });
            out
        }
        Page::Character
        | Page::CharacterBody
        | Page::CharacterFace
        | Page::CharacterHair
        | Page::CharacterHairAge
        | Page::CharacterFacialHair
        | Page::CharacterMakeup
        | Page::CharacterPick(_) => super::character::rows(page, &riders.active()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::riders::Rider;

    fn riders() -> Riders {
        let mut r = Riders::default();
        r.add(Rider {
            name: "Alex".into(),
            weight_kg: 78.0,
            height_cm: None,
            ftp_w: Some(250),
            // Saved before 2026-12-01 without a bike: the road bike.
            bike: None,
            ..Rider::default()
        })
        .unwrap();
        r.add(Rider {
            name: "Anna".into(),
            weight_kg: 61.5,
            bike: None,
            ..Rider::default()
        })
        .unwrap();
        r
    }

    fn row<'a>(rows: &'a [Row], label: &str) -> &'a Row {
        rows.iter().find(|r| r.label == label).expect(label)
    }

    fn cmd(line: &str) -> Option<Activate> {
        Some(Activate::Command(line.into()))
    }

    /// Display → HUD → VR headset (spec 14 Phase 11, merged onto main):
    /// the headset's four settings on their own page.
    #[test]
    fn the_vr_page_has_the_headset_and_the_bike_computer() {
        let none = Riders::default();
        let s = Settings::default();
        let hud = rows(Page::Hud, &s, &none);
        assert!(hud.len() <= 6);
        let r = row(&hud, "VR headset");
        assert_eq!(r.confirm, Some(Activate::Open(Page::Vr)));
        assert_eq!(r.value.as_deref(), Some("computer 275 %"));
        assert_eq!(Page::Vr.parent(), Some(Page::Hud));
        let page = rows(Page::Vr, &s, &none);
        assert_eq!(page.len(), 5);
        for r in &page {
            assert!(r.label.chars().count() <= MAX_ROW_CHARS);
        }
        assert!(!crate::settings::applies(
            "vr.enabled",
            crate::menu::model::Platform::Browser
        ));
        assert!(crate::settings::applies(
            "vr.computer_size",
            crate::menu::model::Platform::Browser
        ));
    }

    /// VR → VR runtime (11E Q18 (b)): the row steps system → wivrn →
    /// monado and back; a manifest path shows its file name and steps to
    /// the words.
    #[test]
    fn the_vr_runtime_row_steps_through_the_runtimes() {
        let none = Riders::default();
        let mut s = Settings::default();
        let page = rows(Page::Vr, &s, &none);
        let r = row(&page, "VR runtime (next start)");
        assert_eq!(r.value.as_deref(), Some("system"));
        assert_eq!(r.right.as_deref(), Some("set vr.runtime wivrn"));
        assert_eq!(r.confirm, cmd("set vr.runtime wivrn"));
        assert_eq!(r.left.as_deref(), Some("set vr.runtime monado"));
        s.set("vr.runtime", "monado").unwrap();
        let page = rows(Page::Vr, &s, &none);
        let r = row(&page, "VR runtime (next start)");
        assert_eq!(r.value.as_deref(), Some("monado"));
        assert_eq!(r.right.as_deref(), Some("set vr.runtime system"));
        s.set("vr.runtime", "/opt/xr/openxr_custom.json").unwrap();
        let page = rows(Page::Vr, &s, &none);
        let r = row(&page, "VR runtime (next start)");
        assert_eq!(r.value.as_deref(), Some("file openxr_custom.json"));
        assert_eq!(r.right.as_deref(), Some("set vr.runtime system"));
        assert_eq!(r.left.as_deref(), Some("set vr.runtime monado"));
        assert!(!crate::settings::applies(
            "vr.runtime",
            crate::menu::model::Platform::Browser
        ));
    }

    /// "Vivid color mode" (spec 11.4.5) is a row of Display itself, 100 %
    /// for a new profile, Left and Right move it by 10 between 0 and 100;
    /// Performance with the FPS counter moved to Graphics for it.
    #[test]
    fn vivid_color_mode_is_a_slider_under_display() {
        let none = Riders::default();
        let mut s = Settings::default();
        let label = "Vivid color mode";
        let display = rows(Page::Display, &s, &none);
        assert!(display.len() <= 6, "the ten-foot rule");
        let r = row(&display, label);
        assert_eq!(r.value.as_deref(), Some("100 %"));
        assert_eq!(r.left.as_deref(), Some("set display.vivid_color_mode 90"));
        assert_eq!(r.right.as_deref(), Some("set display.vivid_color_mode 100"));
        s.set("display.vivid_color_mode", "0").unwrap();
        let display = rows(Page::Display, &s, &none);
        let r = row(&display, label);
        assert_eq!(r.value.as_deref(), Some("0 %"));
        assert_eq!(r.right.as_deref(), Some("set display.vivid_color_mode 10"));
        assert!(s.set("display.vivid_color_mode", "101").is_err());
        for p in [
            crate::menu::model::Platform::Desktop,
            crate::menu::model::Platform::Browser,
        ] {
            assert!(crate::settings::applies("display.vivid_color_mode", p));
        }

        let graphics = rows(Page::Graphics, &s, &none);
        assert!(graphics.len() <= 6);
        let r = row(&graphics, "Performance");
        assert_eq!(r.confirm, Some(Activate::Open(Page::Performance)));
        assert_eq!(Page::Performance.parent(), Some(Page::Graphics));
        let page = rows(Page::Performance, &s, &none);
        assert!(page.iter().any(|r| r.label == "FPS counter"));
    }

    /// Graphics → Ride photographer (spec 2.11 Q5): the own photographer
    /// and the other riders' photographers on their own page (Graphics
    /// keeps six rows), the row's value saying what is hidden.
    #[test]
    fn the_photographer_page_has_the_others_switch() {
        let none = Riders::default();
        let s = Settings::default();
        let graphics = rows(Page::Graphics, &s, &none);
        assert!(graphics.len() <= 6);
        let r = row(&graphics, "Ride photographer");
        assert_eq!(r.confirm, Some(Activate::Open(Page::Photographer)));
        assert_eq!(r.value.as_deref(), Some("on"));
        assert_eq!(Page::Photographer.parent(), Some(Page::Graphics));
        let page = rows(Page::Photographer, &s, &none);
        assert_eq!(page.len(), 2);
        let mine = row(&page, "My photographer");
        assert_eq!(mine.confirm, cmd("set photographer.enabled off"));
        let others = row(&page, "Other riders' photographers");
        assert_eq!(others.value.as_deref(), Some("on"), "shown by default");
        assert_eq!(others.confirm, cmd("set photographer.others off"));
        for r in &page {
            assert!(r.label.chars().count() <= MAX_ROW_CHARS);
        }
        let (hidden, _) = Settings::parse("[photographer]\nothers = false\n").unwrap();
        let g = rows(Page::Graphics, &hidden, &none);
        assert_eq!(
            row(&g, "Ride photographer").value.as_deref(),
            Some("on, others hidden")
        );
        let p = rows(Page::Photographer, &hidden, &none);
        assert_eq!(
            row(&p, "Other riders' photographers").confirm,
            cmd("set photographer.others on")
        );
        let (both, _) =
            Settings::parse("[photographer]\nenabled = false\nothers = false\n").unwrap();
        assert_eq!(
            row(&rows(Page::Graphics, &both, &none), "Ride photographer")
                .value
                .as_deref(),
            Some("off, others hidden")
        );
    }

    #[test]
    fn graphics_opens_the_world_detail_with_the_ground_detail() {
        // Spec 4.6.2 Q1: Display → Graphics → World detail (Graphics is
        // full: six rows) holds the sky and `display.ground_detail`.
        let s = Settings::default();
        let graphics = rows(Page::Graphics, &s, &Riders::default());
        assert!(graphics.len() <= 6);
        let wd = row(&graphics, "World detail");
        assert_eq!(wd.confirm, Some(Activate::Open(Page::WorldDetail)));
        assert_eq!(wd.value.as_deref(), Some("sky atmosphere, ground auto"));
        let page = rows(Page::WorldDetail, &s, &Riders::default());
        assert!(page.len() <= 6);
        let gd = row(&page, "Ground detail");
        assert_eq!(gd.value.as_deref(), Some("auto"));
        assert_eq!(gd.right, Some("set display.ground_detail off".into()));
        assert_eq!(gd.left, Some("set display.ground_detail full".into()));
        assert!(page.iter().any(|r| r.label == "Sky"));
        assert_eq!(Page::WorldDetail.parent(), Some(Page::Graphics));
        assert!(Page::WorldDetail.title().is_ascii());
        assert!(Page::WorldDetail.notes().iter().all(|t| t.is_ascii()));
    }

    #[test]
    fn setting_rows_run_set_commands() {
        let (s, _) = Settings::parse("[display]\ncamera = \"side\"\n").unwrap();
        let display = rows(Page::Display, &s, &Riders::default());
        // HUD: its own page (the HUD, the navigation map, the GPS line).
        assert_eq!(row(&display, "HUD").value.as_deref(), Some("on"));
        assert_eq!(
            row(&display, "HUD").confirm,
            Some(Activate::Open(Page::Hud))
        );
        let hud_page = rows(Page::Hud, &s, &Riders::default());
        let hud = row(&hud_page, "HUD");
        assert_eq!(hud.value.as_deref(), Some("on"));
        assert_eq!(hud.confirm, cmd("set display.hud off"));
        assert_eq!(hud.left.as_deref(), Some("set display.hud off"));
        let map = row(&hud_page, "Navi");
        assert_eq!(map.value.as_deref(), Some("on"));
        assert_eq!(map.confirm, cmd("set display.map off"));
        let navi = row(&hud_page, "Navi screens");
        assert_eq!(navi.value.as_deref(), Some("5 on, switch: both"));
        assert_eq!(navi.confirm, Some(Activate::Open(Page::NaviScreens)));
        assert_eq!(Page::NaviScreens.parent(), Some(Page::Hud));
        let navi_page = rows(Page::NaviScreens, &s, &Riders::default());
        assert_eq!(
            row(&navi_page, "Switch automatically").value.as_deref(),
            Some("both")
        );
        let zoom = row(&navi_page, "Map zoom");
        assert_eq!(zoom.value.as_deref(), Some("auto"));
        assert_eq!(zoom.right.as_deref(), Some("set display.map_zoom 1"));
        let (off, _) = Settings::parse("[display]\nmap = false\n").unwrap();
        assert_eq!(
            row(&rows(Page::Display, &off, &Riders::default()), "HUD")
                .value
                .as_deref(),
            Some("on, no map")
        );
        // Display → Camera (spec 3.2.6 C4): a page of its own.
        let cam = row(&display, "Camera");
        assert_eq!(cam.value.as_deref(), Some("side, no auto reset"));
        assert_eq!(cam.confirm, Some(Activate::Open(Page::Camera)));
        assert_eq!(Page::Camera.parent(), Some(Page::Display));
        let page = rows(Page::Camera, &s, &Riders::default());
        assert!(page.len() <= 6, "the ten-foot rule");
        let persp = row(&page, "Perspective");
        assert_eq!(persp.value.as_deref(), Some("side"));
        assert_eq!(persp.right.as_deref(), Some("set display.camera top"));
        assert_eq!(persp.left.as_deref(), Some("set display.camera chase"));
        // *Reset camera view after* (decided 2026-12-16, C4 (a)): in
        // place of "Return", its five choices, `never` the default (C1).
        assert!(
            page.iter().all(|r| r.label != "Return"),
            "the old row is gone"
        );
        assert_eq!(page[2].label, "Reset camera view after");
        let reset = row(&page, "Reset camera view after");
        assert_eq!(reset.value.as_deref(), Some("never"));
        assert_eq!(
            reset.right.as_deref(),
            Some("set controls.camera_reset_after 2s"),
            "the choices wrap round"
        );
        assert_eq!(
            reset.left.as_deref(),
            Some("set controls.camera_reset_after 30s")
        );
        let mut seen = vec!["never".to_string()];
        let mut at = s.clone();
        for _ in 0..5 {
            let page = rows(Page::Camera, &at, &Riders::default());
            let r = row(&page, "Reset camera view after");
            let next = r.right.clone().expect("a choice to the right");
            let value = next.rsplit(' ').next().unwrap().to_string();
            at.set("controls.camera_reset_after", &value).unwrap();
            seen.push(value);
        }
        assert_eq!(seen, ["never", "2s", "10s", "20s", "30s", "never"]);
        assert_eq!(row(&page, "Right stick").value.as_deref(), Some("orbit"));
        assert_eq!(row(&page, "Stick speed (%)").value.as_deref(), Some("100"));
        assert_eq!(
            row(&page, "Stick speed (%)").right.as_deref(),
            Some("set controls.camera_sensitivity 110")
        );
        assert_eq!(row(&page, "Invert Y").value.as_deref(), Some("off"));
        let (off, _) =
            Settings::parse("[controls]\ncamera_reset_after = \"20s\"\ncamera_stick = \"off\"\n")
                .unwrap();
        assert_eq!(
            row(&rows(Page::Display, &off, &Riders::default()), "Camera")
                .value
                .as_deref(),
            Some("chase, reset after 20s, stick off")
        );
        assert_eq!(
            row(&display, "Units").confirm,
            cmd("set display.units imperial")
        );
        let trainer = rows(Page::Trainer, &s, &Riders::default());
        let d = row(&trainer, "Difficulty (%)");
        assert_eq!(d.value.as_deref(), Some("50"));
        assert_eq!(d.left.as_deref(), Some("set trainer.difficulty 45"));
        assert_eq!(d.right.as_deref(), Some("set trainer.difficulty 55"));
        assert_eq!(d.confirm, None);
        assert_eq!(
            trainer.len(),
            3,
            "the settings; the devices from menu::devices"
        );
        let wheel = row(&trainer, "Wheel circumference (mm)");
        assert_eq!(wheel.value.as_deref(), Some("bike"));
        assert_eq!(wheel.confirm, cmd("set trainer.wheel_mm 2096"));
        assert_eq!(crate::settings::wheel_mm("bike"), None);
        assert_eq!(crate::settings::wheel_mm("2105"), Some(2105));
        let controls = rows(Page::Controls, &s, &Riders::default());
        assert_eq!(controls[0].confirm, cmd("set controls.autodrive off"));
        let strava = rows(Page::Strava, &s, &Riders::default());
        assert!(strava.len() <= 6, "the ten-foot rule");
        assert_eq!(
            row(&strava, "Upload in your browser").confirm,
            Some(Activate::Open(Page::HistoryRides))
        );
        assert_eq!(
            row(&strava, "Upload now").confirm,
            cmd("strava.sync --retry")
        );
        // The automatic upload of the S recordings (spec 2.8.1 Q6).
        let auto = row(&strava, "Automatic upload");
        assert_eq!(auto.value.as_deref(), Some("on"));
        assert_eq!(auto.confirm, cmd("set strava.auto_upload off"));
        let (off, _) = Settings::parse("[strava]\nauto_upload = false\n").unwrap();
        let strava = rows(Page::Strava, &off, &Riders::default());
        assert_eq!(
            row(&strava, "Automatic upload").value.as_deref(),
            Some("off")
        );
    }

    /// K6 (spec §14 Phase 12): the Organiser rules page, six rows of
    /// `event.*` settings (`auto` by the event's kind).
    #[test]
    fn the_organiser_rules_page_sets_the_event_settings() {
        let (s, _) = Settings::parse("[event]\naids = \"on\"\n").unwrap();
        let r = rows(Page::EventRules, &s, &Riders::default());
        assert!(r.len() <= 6, "the ten-foot rule");
        let c = row(&r, "Collisions");
        assert_eq!(c.value.as_deref(), Some("auto"));
        assert_eq!(c.right.as_deref(), Some("set event.collisions off"));
        assert_eq!(row(&r, "Riding aids allowed").value.as_deref(), Some("on"));
        assert_eq!(
            row(&r, "Neutral service").confirm,
            cmd("set event.neutral_service on")
        );
        assert_eq!(
            row(&r, "DNF when badly injured").confirm,
            cmd("set event.dnf_injured on")
        );
        assert_eq!(Page::EventRules.title(), "Organiser rules");
    }

    #[test]
    fn workshop_selects_the_rider() {
        let s = Settings::default();
        let r = riders();
        let w = rows(Page::Workshop, &s, &r);
        assert_eq!(w.len(), 5);
        assert_eq!(w[0].value.as_deref(), Some("78 kg, FTP 250 W - riding"));
        assert_eq!(w[1].value.as_deref(), Some("61.5 kg"));
        assert_eq!(w[1].confirm, cmd("riders.select \"Anna\""));
        // The bike of the active rider (the first).
        assert_eq!(w[2].label, "Bike");
        assert_eq!(
            w[2].value.as_deref(),
            Some("Road - standard, frame #1E1E22, jersey #FF1472")
        );
        assert_eq!(w[2].confirm, Some(Activate::Open(Page::Bike(0))));
        // The character (spec §14 Phase 4, 4N N10).
        assert_eq!(w[3].label, "Character");
        assert_eq!(
            w[3].confirm,
            Some(Activate::Run(DRESSING_ROOM_LINE.into())),
            "the dressing room (4C, v7.96)"
        );
        assert!(w[3].value.as_deref().unwrap().contains("body a, normal"));
        assert_eq!(w[4].confirm, Some(Activate::Open(Page::Riders)));
        // Without profiles: the default rider, and the way to the editor.
        let w = rows(Page::Workshop, &s, &Riders::default());
        assert_eq!(w[0].value.as_deref(), Some("75 kg - riding (default)"));
        assert_eq!(w[0].confirm, None);
        assert_eq!(w[1].confirm, None, "no profile to give a bike");
        assert_eq!(w[2].confirm, Some(Activate::Run(DRESSING_ROOM_LINE.into())));
        assert_eq!(w[3].confirm, Some(Activate::Open(Page::Riders)));
        // The character's pages come from `menu::character`, for the
        // active rider; they go back to the Workshop.
        for p in super::super::character::PAGES {
            assert!(!rows(p, &s, &r).is_empty(), "{p:?}");
            assert_eq!(p.parent(), Some(Page::Character));
        }
        assert_eq!(Page::Character.parent(), Some(Page::Workshop));
    }

    #[test]
    fn rider_pages_edit_the_profile() {
        let s = Settings::default();
        let r = riders();
        let list = rows(Page::Riders, &s, &r);
        assert_eq!(list[1].confirm, Some(Activate::Open(Page::Rider(1))));
        let add = format!("riders.add \"{}\"", r.new_name());
        assert_eq!(list.last().unwrap().confirm, cmd(&add));
        let alex = rows(Page::Rider(0), &s, &r);
        let weight = row(&alex, "Weight");
        assert_eq!(weight.value.as_deref(), Some("78 kg"));
        assert_eq!(
            weight.left.as_deref(),
            Some("riders.edit \"Alex\" --weight 77")
        );
        assert_eq!(
            weight.right.as_deref(),
            Some("riders.edit \"Alex\" --weight 79")
        );
        // No height yet: ← / → start at 175 cm.
        let height = row(&alex, "Height");
        assert_eq!(height.value.as_deref(), Some("-"));
        assert_eq!(
            height.right.as_deref(),
            Some("riders.edit \"Alex\" --height 175")
        );
        assert_eq!(
            row(&alex, "FTP").left.as_deref(),
            Some("riders.edit \"Alex\" --ftp 245")
        );
        assert_eq!(
            row(&alex, "Delete this rider").confirm,
            cmd("riders.remove \"Alex\"")
        );
        // The weight stays in range at the ends.
        let mut light = Riders::default();
        light
            .add(Rider {
                name: "Kid".into(),
                weight_kg: 30.0,
                ..Rider::default()
            })
            .unwrap();
        assert_eq!(
            row(&rows(Page::Rider(0), &s, &light), "Weight")
                .left
                .as_deref(),
            Some("riders.edit \"Kid\" --weight 30")
        );
        assert!(rows(Page::Rider(9), &s, &r).is_empty());
    }

    #[test]
    fn bike_page_edits_bike_and_look() {
        let s = Settings::default();
        let mut r = riders();
        let b = rows(Page::Bike(1), &s, &r);
        let bike = row(&b, "Bike");
        assert_eq!(bike.value.as_deref(), Some("Road - standard"));
        assert_eq!(
            bike.right.as_deref(),
            Some("riders.edit \"Anna\" --bike road-aero")
        );
        assert_eq!(
            bike.left.as_deref(),
            Some("riders.edit \"Anna\" --bike folding")
        );
        assert_eq!(
            row(&b, "Physics").value.as_deref(),
            Some("8 kg bike, CdA 0.320, Crr 0.0040")
        );
        let jersey = row(&b, "Jersey colour");
        assert_eq!(jersey.value.as_deref(), Some("#FF1472"));
        assert_eq!(
            jersey.right.as_deref(),
            Some("riders.edit \"Anna\" --jersey-color #E53935")
        );
        assert_eq!(
            row(&b, "Kit").right.as_deref(),
            Some("riders.edit \"Anna\" --kit band")
        );
        // Another bike: its own numbers; the colours stay.
        r.edit(
            "Anna",
            crate::riders::RiderEdit {
                bike: Some(ocw_core::ProfileId::Gravel),
                ..Default::default()
            },
        )
        .unwrap();
        let b = rows(Page::Bike(1), &s, &r);
        assert_eq!(row(&b, "Bike").value.as_deref(), Some("Gravel"));
        assert_eq!(
            row(&b, "Physics").value.as_deref(),
            Some("9 kg bike, CdA 0.325, Crr 0.0045")
        );
        assert_eq!(
            row(&b, "Bike").right.as_deref(),
            Some("riders.edit \"Anna\" --bike mtb")
        );
        assert!(rows(Page::Bike(9), &s, &r).is_empty());
    }

    #[test]
    fn audio_page_sets_volumes_and_the_output() {
        let s = Settings::default();
        let devices = AudioDevices {
            names: vec!["Speakers".into(), "USB Headset".into()],
            current: Some("Speakers".into()),
            fell_back: false,
        };
        let a = audio_rows(&s, &devices);
        assert!(a.len() < crate::menu::model::MAX_ITEMS, "fits one page");
        let master = row(&a, "Master volume");
        assert_eq!(master.value.as_deref(), Some("80"));
        assert_eq!(master.left.as_deref(), Some("set audio.master 75"));
        assert_eq!(master.right.as_deref(), Some("set audio.master 85"));
        assert_eq!(master.confirm, cmd("audio.play test"));
        // Voice opens the voice chat page (Settings → Audio, voice →
        // Voice; spec 14 Phase 18).
        assert_eq!(row(&a, "Voice").confirm, Some(Activate::Open(Page::Voice)));
        let others = row(&a, "Other riders");
        assert_eq!(others.value.as_deref(), Some("80"));
        assert_eq!(others.left.as_deref(), Some("set audio.others 75"));
        assert_eq!(others.confirm, cmd("audio.play test-others"));
        assert_eq!(row(&a, "Mute").confirm, cmd("set audio.mute on"));
        let out = row(&a, "Output");
        assert_eq!(out.value.as_deref(), Some("default"));
        assert_eq!(out.right.as_deref(), Some("set audio.output \"Speakers\""));
        assert_eq!(
            out.left.as_deref(),
            Some("set audio.output \"USB Headset\"")
        );
        // A chosen device: steps on from it.
        let (s, _) = Settings::parse("[audio]\noutput = \"USB Headset\"\n").unwrap();
        let out = row(&audio_rows(&s, &devices), "Output").clone();
        assert_eq!(out.value.as_deref(), Some("USB Headset"));
        assert_eq!(out.right.as_deref(), Some("set audio.output \"default\""));
        // Unplugged: still in the list, marked; the default plays.
        let (s, _) = Settings::parse("[audio]\noutput = \"Old DAC\"\n").unwrap();
        let out = row(&audio_rows(&s, &devices), "Output").clone();
        assert_eq!(out.value.as_deref(), Some("Old DAC (gone)"));
        assert_eq!(out.left.as_deref(), Some("set audio.output \"default\""));
        assert_eq!(out.right.as_deref(), Some("set audio.output \"Speakers\""));
        // No devices (headless): the default, said plainly.
        let a = rows(Page::Audio, &Settings::default(), &Riders::default());
        let out = row(&a, "Output");
        assert_eq!(out.value.as_deref(), Some("default (none)"));
        assert_eq!(out.right.as_deref(), Some("set audio.output \"default\""));
        // Long names are cut for the ten-foot UI.
        let name = "Default ALSA Output (currently PipeWire Media Server)";
        let long = AudioDevices {
            names: vec![name.into()],
            current: Some(name.into()),
            fell_back: false,
        };
        let (s, _) = Settings::parse(&format!("[audio]\noutput = \"{name}\"\n")).unwrap();
        let v = row(&audio_rows(&s, &long), "Output").value.clone();
        assert_eq!(v.as_deref(), Some("Default ALSA..."));
        let v = row(&audio_rows(&s, &AudioDevices::default()), "Output")
            .value
            .clone();
        assert_eq!(v.as_deref(), Some("Defaul... (gone)"));
    }

    #[test]
    fn page_parents() {
        assert_eq!(Page::Bike(0).parent(), Some(Page::Workshop));
        assert_eq!(Page::Rider(2).parent(), Some(Page::Riders));
        assert_eq!(Page::Workshop.parent(), None);
    }
}
