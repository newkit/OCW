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
        a.world().contains_resource::<Session>()
            && (away(a, andorra(1_500.0)) < 60.0 || rides(a) == 1)
    });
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
