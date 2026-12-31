//! The browser's one loading screen (spec 14 Phase 10, 10G *One loading
//! screen*): what the page's `#ocw-status` shows from the app's first
//! frame to the ride – the world's load, the connect notice and the last
//! frames under the start cover, with the time since the page started
//! and the still-working note (`ocw_ui::loading_screen`, the rule). The
//! page writes it (`crate::browser`, wasm only); this module decides it,
//! so the tests run the same systems headless.

use bevy::prelude::*;
use ocw_ui::loading_screen::{LoadingScreen, StartStage, WorldStage};
use ocw_ui::start_cover::StartCover;

use crate::plugin::Session;
use crate::world::WorldStream;

/// The screen now (written by [`step_loading_screen`], read by the page).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Loading {
    /// When this ride began to load (s of the page's clock; 0: with the
    /// page): *Where I am* starts another ride in the page.
    pub since_s: f64,
    pub screen: LoadingScreen,
    /// The world's heading, kept for the start under the cover.
    heading: Option<String>,
}

/// The seconds since the page started (`performance.now()` in the
/// browser; tests set their own). Without it: the app's time.
#[derive(Resource, Clone, Copy)]
pub struct PageClock(pub fn() -> f64);

/// The loading screen's systems.
pub struct LoadingPlugin;

impl Plugin for LoadingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Loading>().add_systems(
            Update,
            step_loading_screen.after(ocw_ui::start_cover::StartCoverSet),
        );
    }
}

/// Decides the screen: the world's lines while it loads, the link's
/// notice and the cover's line after; a world that failed ends the cover
/// (the error is the screen).
pub fn step_loading_screen(
    time: Res<Time>,
    clock: Option<Res<PageClock>>,
    stream: Option<Res<WorldStream>>,
    session: Option<Res<Session>>,
    dialog: Option<Res<ocw_ui::trust::TrustDialog>>,
    cover: Option<ResMut<StartCover>>,
    mut loading: ResMut<Loading>,
) {
    let failed = stream.as_ref().and_then(|s| s.failed_to_load()).is_some();
    let world = match &stream {
        None => WorldStage::None,
        Some(_) if failed => WorldStage::Failed(&[]),
        Some(s) if !s.started => WorldStage::Loading(&s.screen),
        Some(_) => WorldStage::Started,
    };
    let world = match (world, &stream) {
        (WorldStage::Failed(_), Some(s)) => WorldStage::Failed(&s.screen),
        (w, _) => w,
    };
    let mut cover = cover;
    if failed && let Some(c) = cover.as_mut().filter(|c| c.covered()) {
        c.fail();
    }
    // The server refused the join: the start failed, the reason is the
    // screen (the cover goes; nothing more comes).
    if let Some(reason) = session.as_ref().and_then(|s| s.0.refused.clone()) {
        if let Some(c) = cover.as_mut().filter(|c| c.covered()) {
            c.fail();
        }
        let next = LoadingScreen::Error(format!("The game server refused the ride: {reason}"));
        if loading.screen != next {
            loading.screen = next;
        }
        return;
    }
    let link = session.as_ref().and_then(|s| s.0.link_notice());
    let stage = StartStage {
        world,
        dialog: dialog.as_ref().is_some_and(|d| d.is_pending()),
        link: link.as_deref(),
        cover: cover.as_deref(),
    };
    let page_s = clock.map_or_else(|| time.elapsed_secs_f64(), |c| (c.0)());
    let Loading {
        screen,
        heading,
        since_s,
    } = &mut *loading;
    let next = LoadingScreen::at(&stage, heading, page_s - *since_s);
    if *screen != next {
        *screen = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{MakeTransport, WebSessionPlugin};
    use crate::session::{RemoteOptions, SessionConfig};
    use ocw_render::RideView;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_ui::start_cover::{CoverFor, Opened};
    use std::time::Duration;

    /// The rider's start on a slow remote server through the app's
    /// systems: one screen from the first frame – the connect notice on
    /// the cover, then "Getting ready" while the frames settle – with the
    /// time since the start and, after 30 s, the still-working note; the
    /// cover waits as long as the connection takes (46 s here, past the
    /// former fixed 45 s), and the screen goes only when the ride shows.
    #[test]
    fn one_loading_screen_from_the_page_to_the_ride() {
        use crate::session::tests::{FakeNet, FakeTransport};
        let game = std::sync::Arc::new(std::sync::Mutex::new(ocw_server::GameServer::new(
            ocw_world::Route::test_hills(),
            ocw_server::ServerConfig {
                bots: 1,
                ..Default::default()
            },
        )));
        let g = game.clone();
        let step = |ms| bevy::time::TimeUpdateStrategy::ManualDuration(Duration::from_millis(ms));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(step(250))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .init_resource::<ocw_render::workshop::WorkshopView>()
            .insert_resource(StartCover::new(CoverFor::Ride))
            .insert_resource(MakeTransport(std::sync::Arc::new(move |_| {
                let mut t = FakeTransport::new(g.clone(), FakeNet::Normal);
                // A slow server: the link is up after 46 s.
                t.connect_after_s = 46.0;
                Box::new(t)
            })))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    name: "Ada Rider".into(),
                    remote: Some(RemoteOptions {
                        url: "https://127.0.0.1:47801/ocw/1".into(),
                        cert_hashes: Vec::new(),
                    }),
                    ..SessionConfig::default()
                },
            });
        let text = |app: &App| app.world().resource::<Loading>().screen.text();
        let now = |app: &App| app.world().resource::<Time>().elapsed_secs_f64();
        app.update();
        app.update();
        assert!(
            text(&app).starts_with("Loading Open Cycling World …\nConnecting to the server …\n0 s"),
            "the connect notice is on the cover, under the page's heading: {}",
            text(&app)
        );
        let mut noted_at = None;
        while now(&app) < 45.5 {
            app.update();
            let t = text(&app);
            assert!(t.contains("Connecting to the server …"), "{t}");
            assert!(t.contains(&format!("{} s", now(&app) as u32)), "{t}");
            if t.contains(ocw_ui::loading_screen::STILL_WORKING_NOTE) {
                noted_at.get_or_insert(now(&app));
            }
        }
        let noted_at = noted_at.expect("the still-working note");
        assert!((30.0..30.6).contains(&noted_at), "{noted_at}");
        assert!(
            app.world().resource::<StartCover>().covered(),
            "no fixed time limit"
        );
        // The link comes up: joined, the frames settle under the cover,
        // then the ride shows.
        app.insert_resource(step(16));
        let mut saw_ready = false;
        let mut n = 0;
        while app.world().resource::<StartCover>().covered() {
            n += 1;
            assert!(n < 2000, "{}", text(&app));
            app.update();
            let t = text(&app);
            saw_ready |= t.contains("Getting ready …");
            let covered = app.world().resource::<StartCover>().covered();
            assert_eq!(
                t.is_empty(),
                !covered,
                "the screen goes with the cover: {t}"
            );
        }
        assert!(saw_ready, "the last step is named");
        assert_eq!(
            app.world().resource::<StartCover>().opened.map(|o| o.1),
            Some(Opened::Settled)
        );
        assert_eq!(
            app.world().resource::<Loading>().screen,
            LoadingScreen::Hidden
        );
    }

    /// A join the server refuses (here: the name is held by another rider
    /// – a test's last run) through the app's systems: the reason is the
    /// screen, the cover goes, the link is closed and nothing more is sent
    /// – before, the cover stayed for good over "Starting the ride …" while
    /// the page kept sending and the server answered "send Hello first"
    /// four times a second (2026-12-21, Tenerife on ocw-test).
    #[test]
    fn a_refused_join_says_why_and_stops() {
        use crate::session::tests::{FakeNet, FakeTransport};
        let game = std::sync::Arc::new(std::sync::Mutex::new(ocw_server::GameServer::new(
            ocw_world::Route::test_hills(),
            ocw_server::ServerConfig::default(),
        )));
        // "Ada Rider" rides there already.
        {
            let mut g = game.lock().unwrap();
            let other = g.connect();
            let first = ocw_client::client::ClientCore::new(
                ocw_world::Route::test_hills(),
                "Ada Rider",
                ocw_core::RiderProfile::new_rider(),
            );
            g.handle(other, &first.hello());
        }
        let g = game.clone();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(16),
            ))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .init_resource::<ocw_render::workshop::WorkshopView>()
            .insert_resource(StartCover::new(CoverFor::Ride))
            .insert_resource(MakeTransport(std::sync::Arc::new(move |_| {
                Box::new(FakeTransport::new(g.clone(), FakeNet::Normal))
            })))
            .add_plugins(WebSessionPlugin {
                config: SessionConfig {
                    name: "Ada Rider".into(),
                    remote: Some(RemoteOptions {
                        url: "https://127.0.0.1:47801/ocw/1".into(),
                        cert_hashes: Vec::new(),
                    }),
                    ..SessionConfig::default()
                },
            });
        for _ in 0..120 {
            app.update();
        }
        let screen = app.world().resource::<Loading>().screen.clone();
        assert!(
            matches!(&screen, LoadingScreen::Error(t)
                if t.starts_with("The game server refused the ride: ") && t.contains("taken")),
            "{screen:?}"
        );
        assert!(
            !app.world().resource::<StartCover>().covered(),
            "the cover goes"
        );
        assert_eq!(
            app.world().resource::<StartCover>().opened.map(|o| o.1),
            Some(Opened::Failed)
        );
        let session = app.world().resource::<crate::plugin::Session>();
        assert!(
            session
                .0
                .refused
                .as_deref()
                .is_some_and(|r| r.contains("taken"))
        );
        assert!(
            matches!(
                session.0.link_status(),
                Some(ocw_server::wire::LinkStatus::Closed(_))
            ),
            "the link is closed: no more inputs, no \"send Hello first\""
        );
        assert!(session.0.client.rider_id().is_none(), "never joined");
    }
}
