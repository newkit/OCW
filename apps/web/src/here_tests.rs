//! The location button at the layer the rider meets it (spec 11.4.3 T4):
//! the page rides a made-up earth, its button says what the browser found,
//! and the ride goes there. All places are made up.

use std::collections::HashMap;
use std::sync::Arc;

use ocw_client::menu::places::distance_km;
use ocw_client::menu::streamed::ListState;
use ocw_ui::globe_roads::{BlockFetch, GlobeBlockFetch};
use ocw_ui::world_list::StreamedWorldsMenu;
use ocw_worldstore::globe_blocks::{BlockAsk, BlockJobs, BlockSource};
use ocw_worldstore::stream::grid::IndexParams;
use ocw_worldstore::stream::made_up::earth;
use ocw_worldstore::stream::{MemoryFetch, MemoryStore};
use ocw_worldstore::world_list::{Answer, ListFetch, ListTrust};

use super::*;
use crate::place_link_tests::{ROOT, page, site_of, strip};
use crate::ui::{DownloadLog, Downloads, WebRecording};
use crate::world::NativeGridDriver;

type Files = Vec<(String, Vec<u8>)>;

/// What the button says next, what it was shown, how often it was stopped.
type Said = (Vec<Event>, Vec<String>, u32);

/// The button's page side.
#[derive(Default, Clone)]
struct Button(Arc<Mutex<Said>>);

impl LocationSource for Button {
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.0.lock().unwrap().0)
    }
    fn stop(&mut self) {
        self.0.lock().unwrap().2 += 1;
    }
    fn show(&mut self, json: &str) {
        self.0.lock().unwrap().1.push(json.into());
    }
}

impl Button {
    fn say(&self, e: Event) {
        self.0.lock().unwrap().0.push(e);
    }
    fn tap(&self, at: (f64, f64), accuracy_m: f64) {
        self.say(Event::Started);
        self.say(Event::Fix(Fix::read(at.0, at.1, accuracy_m).unwrap()));
    }
    fn shown(&self) -> serde_json::Value {
        let g = self.0.lock().unwrap();
        serde_json::from_str(g.1.last().map_or("{}", |s| s)).unwrap()
    }
}

struct Blocks {
    fetch: MemoryFetch,
    source: BlockSource,
}

fn trust() -> IndexParams {
    IndexParams {
        trust: earth::trust(),
        now_unix_s: ocw_server::unix_now_ms() / 1000,
        policy: ocw_world::manifest::UnsignedPolicy::Refuse,
    }
}

impl BlockFetch for Blocks {
    fn request(&self, ask: BlockAsk, jobs: BlockJobs) {
        let store: Option<&MemoryStore> = None;
        let got = bevy::tasks::block_on(self.source.lines(&self.fetch, &ask, &trust(), store));
        if let Err(e) = &got {
            eprintln!("{}: {e}", ask.key.block.name());
        }
        jobs.put(ask.key, got);
    }
}

fn two_regions(name: &str) -> Files {
    site_of(
        name,
        &[
            ("andorra", strip(earth::andorra(), None)),
            ("vaduz", strip(earth::vaduz(), None)),
        ],
    )
}

/// The page riding near `x` on the road at Vaduz, with its button.
fn riding(files: &Files, x: f64) -> (App, Button) {
    let at = vaduz(x);
    let mut app = page(files, &format!("?world={ROOT}%23{:.6}%2C{:.6}", at.0, at.1)).unwrap();
    let by_url: HashMap<_, _> = files.iter().cloned().collect();
    let p = trust();
    let list = ListFetch::with(
        "https://files.invalid/worlds/catalogue.json",
        ListTrust {
            trust: p.trust,
            now_unix_s: p.now_unix_s,
            policy: p.policy,
        },
        Default::default(),
    )
    .run(|u| by_url.get(u).cloned().map_or(Answer::Missing, Answer::Body))
    .unwrap();
    let mut menu = StreamedWorldsMenu::default();
    menu.0.last.clone_from(&list.worlds);
    menu.0.state = ListState::Loaded(list.worlds);
    let button = Button::default();
    app.insert_resource(menu)
        .insert_resource(GlobeBlockFetch(Box::new(Blocks {
            fetch: MemoryFetch::with(files.clone()),
            source: BlockSource::default(),
        })))
        .insert_resource(HereIcon::new(Default::default(), Box::new(button.clone())));
    (app, button)
}

fn vaduz(x: f64) -> (f64, f64) {
    earth::on_road(&earth::vaduz(), x)
}

fn andorra(x: f64) -> (f64, f64) {
    earth::on_road(&earth::andorra(), x)
}

/// Frames until `done`, with the next map's driver as the page starts it.
fn until(app: &mut App, files: &Files, what: &str, done: impl Fn(&App) -> bool) {
    let start = std::time::Instant::now();
    let mut ride = app.world().resource::<RideCount>().0;
    let mut said = Vec::new();
    while !done(app) {
        let here = &app.world().resource::<HereIcon>().here;
        let now = format!("{:?} {:?} {:?}", here.light(), here.note(), here.question());
        if said.last() != Some(&now) {
            said.push(now);
        }
        assert!(
            start.elapsed().as_secs() < 30,
            "{what}: ride {ride}, {said:?}"
        );
        app.update();
        let now = app.world().resource::<RideCount>().0;
        if now != ride {
            ride = now;
            let s = app.world().resource::<WorldStream>();
            let (shared, opts) = (s.shared.clone(), s.options.clone());
            let site = || MemoryFetch::with(files.to_vec());
            let store = Arc::new(MemoryStore::default());
            let d = NativeGridDriver::open(site, store, &opts, false, &shared).unwrap();
            app.insert_resource(d);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// How far the rider is from `at` (km).
fn away(app: &App, at: (f64, f64)) -> f64 {
    ocw_ui::places::here(app.world()).map_or(f64::MAX, |p| distance_km(p, at))
}

fn rides(app: &App) -> u64 {
    app.world().resource::<RideCount>().0
}

fn marked(app: &App) -> bool {
    app.world().resource::<RideView>().here.is_some()
}

/// The place as text, in every length somebody could write it.
fn says(text: &str, at: (f64, f64)) -> bool {
    [at.0, at.1]
        .iter()
        .any(|v| text.contains(&format!("{v:.3}")))
}

#[test]
fn a_tap_in_the_loaded_map_moves_the_rider_there_and_a_second_hides_the_place() {
    let files = two_regions("here");
    let (mut app, button) = riding(&files, 1_500.0);
    let at = vaduz(2_300.0);
    button.tap(at, 12.0);
    until(&mut app, &files, "never there", |a| away(a, at) < 0.1);
    assert_eq!(rides(&app), 0, "the map was loaded again");
    until(&mut app, &files, "no marker", marked);
    assert_eq!(button.shown()["state"], "on");
    // The place moves on, the rider is not taken along.
    let next = vaduz(2_360.0);
    button.say(Event::Fix(Fix::read(next.0, next.1, 5.0).unwrap()));
    let before = app.world().resource::<RideView>().here;
    until(&mut app, &files, "the marker stands", |a| {
        a.world().resource::<RideView>().here != before
    });
    assert!(away(&app, at) < 0.1);
    // Nothing says where: the log line, the page's icon.
    let line = app.world().resource::<WorldStream>().status_line(None);
    assert!(!line.contains("rider"), "{line}");
    for shown in &button.0.lock().unwrap().1 {
        assert!(!says(shown, at), "{shown}");
    }
    button.say(Event::Stopped);
    app.update();
    app.update();
    assert!(!marked(&app));
    assert_eq!(button.shown()["state"], "off");
}

#[test]
fn location_deadlines_are_real_seconds_even_with_slow_frames() {
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    let files = two_regions("here-time");
    let (mut app, button) = riding(&files, 1_500.0);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(3)));
    // At three seconds per frame the simulation advances by only 250 ms.
    // Wait the full 30 seconds if the browser reports nothing.
    button.say(Event::Started);
    app.update();
    for _ in 0..9 {
        app.update();
    }
    assert_eq!(button.shown()["state"], "searching");
    app.update();
    assert_eq!(button.shown()["state"], "refused");
    // Wait six seconds for a better fix, then use what we have.
    button.tap(vaduz(1_510.0), 300.0);
    app.update();
    app.update();
    assert_eq!(button.shown()["state"], "searching");
    app.update();
    app.update();
    assert_eq!(button.shown()["state"], "on");
}

#[test]
fn changing_maps_saves_the_old_ride_only_after_consent() {
    use ocw_client::recording::Sample;
    use ocw_ui::history::TrainingHistory;

    let files = two_regions("here-recording");
    let (mut app, button) = riding(&files, 1_500.0);
    let downloads = DownloadLog::default();
    let mut rec = WebRecording::new(true);
    let track = ocw_world::Route::test_hills();
    for second in 0..=10 {
        let t = f64::from(second);
        let sample = Sample {
            game_s: t,
            distance: 10.0 * t,
            speed: 10.0,
            ..Default::default()
        };
        rec.recorder
            .observe(&track, None, sample, 1_790_000_000 + i64::from(second));
    }
    let fit = ocw_fit::encode(&rec.recorder.clone().finish().unwrap().activity);
    app.insert_resource(rec)
        .insert_resource(Downloads::logged(downloads.clone()));
    assert_eq!(ride_now(app.world()).unwrap().ridden_m, 100.0);
    let target = andorra(2_300.0);
    for yes in [false, true] {
        button.tap(target, 8.0);
        until(&mut app, &files, "no question", |_| {
            !button.shown()["question"].is_null()
        });
        assert!(button.shown()["question"].to_string().contains("is saved"));
        assert!(downloads.lock().unwrap().is_empty());
        button.say(Event::Answer(yes));
        app.update();
        if !yes {
            app.update();
            assert_eq!(rides(&app), 0);
            assert_eq!(ride_now(app.world()).unwrap().ridden_m, 100.0);
        }
    }
    until(&mut app, &files, "not switched", |a| {
        a.world().contains_resource::<Session>() && away(a, target) < 0.1
    });
    assert_eq!(ride_now(app.world()).unwrap().ridden_m, 0.0);
    let files = downloads.lock().unwrap();
    let fits: Vec<_> = files
        .iter()
        .filter(|(name, _, _)| name.ends_with(".fit"))
        .collect();
    assert_eq!(fits.len(), 1);
    assert_eq!(fits[0].2, fit);
    let history = app.world().resource::<TrainingHistory>();
    assert_eq!(history.history.rides.len(), 1);
    assert_eq!(history.history.rides[0].distance_m, 100.0);
    assert_eq!(history.fits.values().next(), Some(&fit));
}

/// Use the browser's real client link, but leave every outgoing message
/// in its queue for the test. No socket or server is involved.
fn capture_link(app: &mut App) -> Arc<Mutex<ocw_server::wire::ClientLink>> {
    use ocw_protocol::v1::{Welcome, server_message::Msg};
    use ocw_server::wire::{ClientLink, encode_frame};

    struct Offline;
    impl crate::session::Transport for Offline {
        fn pump(&mut self, _: &Arc<Mutex<ClientLink>>, _: f64) {}
    }

    let link: Arc<Mutex<ClientLink>> = Arc::default();
    let client = app
        .world_mut()
        .remove_resource::<Session>()
        .unwrap()
        .0
        .client;
    app.insert_resource(Session(WebSession::remote(
        client,
        "https://room.invalid/".into(),
        link.clone(),
        Box::new(Offline),
        0.0,
    )));
    {
        let mut wire = link.lock().unwrap();
        wire.on_connected(0.0, Some(1200));
        // The link uses datagrams only after the server's first answer.
        // Consume it here, since the client has already joined the ride.
        let answer = ocw_protocol::server_message(Msg::Welcome(Welcome::default()));
        let welcome = ocw_protocol::encode(&answer);
        wire.on_stream_data(0.01, &encode_frame(&welcome).unwrap());
        assert_eq!(wire.receive(), [welcome]);
    }
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::from_millis(100),
    ));
    link
}

#[test]
fn ride_downloads_and_server_messages_omit_the_device_readings() {
    use ocw_client::recording::observe_client;
    use ocw_server::wire::Outgoing;
    use ocw_ui::look_around::LookIcon;

    let files = two_regions("here-fit");
    let (mut app, button) = riding(&files, 2_265.0);
    let link = capture_link(&mut app);
    // A precise reading well off the road. The rider is already close
    // enough to stay on the same road in the same room.
    let z = ocw_worldstore::stream::made_up::ROAD_Z;
    let fix = earth::vaduz().projection().unproject([2_300.0, z + 38.5]);
    button.tap(fix, 1.0);
    until(&mut app, &files, "no marker", |a| {
        marked(a) && away(a, fix) < 0.1
    });
    let angles = [154.738_245, 77.318_946, 11.703_266];
    let [a, b, g] = angles;
    {
        let mut icon = app.world_mut().resource_mut::<LookIcon>();
        icon.view
            .event(crate::look_around::event_of("on", &[]).unwrap());
        icon.view.event(
            crate::look_around::event_of("turn", &[a, b, g, 1.0, f64::NAN, f64::NAN, 0.0]).unwrap(),
        );
    }
    for _ in 0..5 {
        app.update();
    }
    assert!(app.world().resource::<LookIcon>().view.is_on());
    assert!(app.world().resource::<Session>().0.is_remote());

    // Sample the actual browser client while looking around. A
    // recording still starts near the device (3.2.9 Q1).
    let mut rec = WebRecording::new(true);
    let client = &app.world().resource::<Session>().0.client;
    for i in 0..3 {
        observe_client(&mut rec.recorder, client, i as f64, 1_790_000_000 + i);
    }
    let activity = rec.recorder.clone().finish().unwrap().activity;
    let start = activity.records[0].position.unwrap();
    assert!((0.04..0.07).contains(&distance_km(start, fix)));
    let downloads = DownloadLog::default();
    app.insert_resource(rec)
        .insert_resource(Downloads::logged(downloads.clone()));
    crate::ui::save_ride(app.world_mut()).unwrap();
    let files = downloads.lock().unwrap();
    let download = |ext| &files.iter().find(|f| f.0.ends_with(ext)).unwrap().2;
    let fit = download(".fit");
    assert_eq!(*fit, ocw_fit::encode(&activity));
    let gpx = std::str::from_utf8(download(".gpx")).unwrap();
    let sent = link.lock().unwrap().take_outgoing();
    assert!(sent.iter().any(|m| matches!(m, Outgoing::Stream(_))));
    assert!(sent.iter().any(|m| matches!(m, Outgoing::Datagram(_))));
    let messages = sent.iter().map(|m| match m {
        Outgoing::Datagram(bytes) | Outgoing::Stream(bytes) => bytes,
    });
    for bytes in messages.chain([fit]) {
        for value in [fix.0, fix.1, a, b, g] {
            assert!(!bytes.windows(8).any(|p| p == value.to_le_bytes()));
            assert!(!bytes.windows(4).any(|p| p == (value as f32).to_le_bytes()));
            assert!(!String::from_utf8_lossy(bytes).contains(&format!("{value:.6}")));
        }
    }
    assert!(angles.iter().all(|v| !gpx.contains(&format!("{v:.6}"))));
    for ((lat, lon), expected) in [(start, true), (fix, false)] {
        let pair = [lat, lon]
            .map(|v| ocw_fit::semicircles(v).to_le_bytes())
            .concat();
        assert_eq!(fit.windows(pair.len()).any(|w| w == pair), expected);
        assert_eq!(
            gpx.contains(&format!(r#"lat="{lat:.7}" lon="{lon:.7}""#)),
            expected
        );
    }
}

#[test]
fn a_place_in_another_region_is_ridden_in_the_same_page() {
    let files = two_regions("here-far");
    let (mut app, button) = riding(&files, 1_500.0);
    let at = andorra(2_300.0);
    button.tap(at, 12.0);
    until(&mut app, &files, "never there", |a| {
        a.world().contains_resource::<Session>() && away(a, at) < 0.1
    });
    assert_eq!(rides(&app), 1);
    until(&mut app, &files, "no marker", marked);
    // The map's address names the block's middle, never the place.
    let s = app.world().resource::<WorldStream>();
    assert!(s.options.spec.starts_with("https://files.invalid/"));
    // The device fix is only needed until the road is picked, even if
    // the rider hasn't turned the marker off yet.
    assert!(s.options.own.is_none());
    assert!(s.session.world.as_ref().is_none_or(|o| o.own.is_none()));
    for text in [
        s.options.spec.clone(),
        s.status_line(None),
        format!("{:?}", s.options),
    ] {
        assert!(!says(&text, at), "{text}");
    }
    // And back again, in the same page.
    button.say(Event::Stopped);
    app.update();
    let home = vaduz(1_500.0);
    button.tap(home, 12.0);
    until(&mut app, &files, "never back", |a| {
        if let Some(s) = a.world().get_resource::<WorldStream>() {
            let g = s.shared.lock().unwrap();
            assert_eq!(g.progress.error, None);
        }
        a.world().contains_resource::<Session>() && away(a, home) < 0.1
    });
    assert_eq!(rides(&app), 2);
}

#[test]
fn opening_a_world_cannot_turn_a_device_fix_into_an_address() {
    let mut options = WorldOptions::new(ROOT);
    let at = vaduz(2_300.0);
    options.own = Some(OwnPlace(at.0, at.1));
    options.open_at_own_place();
    assert_eq!(options.spec, ROOT);
    let config = options.stream_config(0).unwrap();
    assert!(!says(&config.world, at));
}

#[test]
fn map_readers_get_a_tile_centre_and_no_room_or_credentials() {
    let files = two_regions("here-tile");
    let (mut app, _) = riding(&files, 1_500.0);
    let at = andorra(2_300.0);
    let mut page = app.world().resource::<PageRide>().0.clone();
    page.room = Some("old-room".into());
    page.start_at = Some(vaduz(1_000.0));
    page.access_token = Some("made up".into());
    app.insert_resource(PageRide::local(page));
    let to = Target {
        lat: at.0,
        lon: at.1,
        own: true,
    };
    let config = ride_at(app.world(), &to).unwrap();
    assert!(config.room.is_none() && config.start_at.is_none() && config.access_token.is_none());
    let opts = config.world.unwrap();
    let tile = opts.own.unwrap();
    assert!((0.001..0.71).contains(&distance_km(at, (tile.0, tile.1))));
    let zone = ocw_world::geo::UtmZone::of(at.0, at.1);
    let (east, north) = zone.forward(tile.0, tile.1);
    for m in [east, north] {
        assert!((m.rem_euclid(1_000.0) - 500.0).abs() < 0.1);
    }
    assert_eq!(
        opts.roads_to_open(false),
        crate::world::RoadsToOpen::Location(vec![ocw_worldstore::stream::grid::LeanAt::LatLon(
            tile.0, tile.1
        ),])
    );
}

#[test]
fn looking_around_without_moving_the_rider_still_hides_the_stream_position() {
    let files = two_regions("here-no-move");
    let (mut app, button) = riding(&files, 1_500.0);
    button.tap(vaduz(1_510.0), 5.0);
    until(&mut app, &files, "no marker", marked);
    assert_eq!(rides(&app), 0);
    let eye = app.world().resource::<RideView>().here.unwrap().at;
    app.world_mut().resource_mut::<RideView>().look_around =
        Some(ocw_render::look_around::LookView {
            eye: [eye[0], 500.0, eye[1]],
            look: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
        });
    // Advance to the next streaming pass with a held camera.
    let mut clock = app.world_mut().resource_mut::<Time>();
    clock.advance_by(std::time::Duration::from_secs(2));
    crate::world::stream_world(app.world_mut());
    let s = app.world().resource::<WorldStream>();
    assert!(!s.status_line(None).contains("rider at"));
}

#[test]
fn outside_the_map_the_nearest_region_is_offered_and_no_empty_map_is_loaded() {
    let files = two_regions("here-outside");
    let (mut app, button) = riding(&files, 1_500.0);
    let was = ocw_ui::places::here(app.world()).unwrap();
    // The lighthouse of a far island.
    button.tap((-37.1, -12.3), 20.0);
    until(&mut app, &files, "no question", |_| {
        !button.shown()["question"].is_null()
    });
    assert!(!marked(&app), "drawn where no map is");
    assert_eq!(rides(&app), 0);
    button.say(Event::Answer(false));
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(rides(&app), 0);
    assert!(away(&app, was) < 0.1);
    // With a yes: to that region.
    button.tap((-37.1, -12.3), 20.0);
    until(&mut app, &files, "no question", |_| {
        !button.shown()["question"].is_null()
    });
    button.say(Event::Answer(true));
    until(&mut app, &files, "never there", |a| {
        a.world().contains_resource::<Session>() && rides(a) == 1 && away(a, andorra(1_500.0)) < 5.0
    });
    assert!(!marked(&app), "the faraway fix is forgotten");
}

#[test]
fn blocks_without_roads_are_never_offered_as_a_new_ride() {
    struct Empty;
    impl BlockFetch for Empty {
        fn request(&self, ask: BlockAsk, jobs: BlockJobs) {
            let lines = ocw_worldstore::globe_blocks::BlockLines {
                key: ask.key.clone(),
                frame: ask.frame,
                lines: Vec::new(),
            };
            jobs.put(ask.key, Ok(lines));
        }
    }

    let files = two_regions("here-empty");
    let (mut app, button) = riding(&files, 1_500.0);
    app.insert_resource(GlobeBlockFetch(Box::new(Empty)));
    let was = ocw_ui::places::here(app.world()).unwrap();
    button.tap((-37.1, -12.3), 20.0);
    until(&mut app, &files, "no answer", |_| {
        let shown = button.shown();
        shown["note"].is_string() || !shown["question"].is_null()
    });
    assert!(button.shown()["question"].is_null());
    assert_eq!(
        button.shown()["note"],
        "Your location is not on our map yet."
    );
    assert!(away(&app, was) < 0.1);
    assert_eq!((rides(&app), marked(&app)), (0, false));
}

#[test]
fn a_ride_with_something_to_lose_is_asked_for() {
    let files = two_regions("here-ask");
    let (mut app, button) = riding(&files, 1_500.0);
    let was = ocw_ui::places::here(app.world()).unwrap();
    // As in a room with others.
    app.world_mut().resource_mut::<HereHost>().ride =
        |w| ride_now(w).map(|r| RideNow { shared: true, ..r });
    let at = andorra(2_300.0);
    button.tap(at, 12.0);
    until(&mut app, &files, "no question", |_| {
        !button.shown()["question"].is_null()
    });
    for _ in 0..20 {
        app.update();
    }
    assert!(away(&app, was) < 0.1, "moved without a yes");
    button.say(Event::Answer(false));
    app.update();
    app.update();
    assert_eq!((rides(&app), marked(&app)), (0, false));
    // Permission withdrawn while a move was still pending.
    button.tap(at, 12.0);
    until(&mut app, &files, "no question", |_| {
        !button.shown()["question"].is_null()
    });
    button.say(Event::Answer(true));
    button.say(Event::Failed(Refusal::Denied));
    app.update();
    app.update();
    assert_eq!((rides(&app), marked(&app)), (0, false));
    assert!(away(&app, was) < 0.1);
    button.tap(at, 12.0);
    until(&mut app, &files, "no question", |_| {
        !button.shown()["question"].is_null()
    });
    button.say(Event::Answer(true));
    until(&mut app, &files, "never there", |a| {
        a.world().contains_resource::<Session>() && away(a, at) < 0.1
    });
    assert!(!app.world().resource::<Session>().0.is_remote());
}

#[test]
fn the_pages_words_and_the_device() {
    use ocw_client::here::Device;
    assert_eq!(event_of("on", 0.0, 0.0, 0.0), Some(Event::Started));
    assert_eq!(
        event_of("denied", 0.0, 0.0, 0.0),
        Some(Event::Failed(Refusal::Denied))
    );
    assert_eq!(event_of("fix", f64::NAN, 0.0, 5.0), None);
    assert_eq!(event_of("else", 0.0, 0.0, 0.0), None);
    let pad = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Safari";
    assert_eq!(device_of(pad, 5), Device::Iphone);
    assert_eq!(device_of(pad, 0), Device::Other);
    assert_eq!(
        device_of("Mozilla/5.0 (Linux; Android 15)", 5),
        Device::Android
    );
    assert!(!format!("{:?}", OwnPlace(47.1, 9.5)).contains("47"));
}
