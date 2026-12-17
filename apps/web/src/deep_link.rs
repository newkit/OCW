//! Deep links into the browser app's workshop (spec 9.2.1 P6): the
//! account page's *Workshop* and *Dressing room* buttons open the page
//! with `open=workshop` / `open=mirror` and `return=` the account page.
//!
//! - **No world:** the page rides nothing in this mode – no world package
//!   is fetched (`world=` is dropped with a note), no server joined, no
//!   bots; the rider stands on the light test route (no power, no
//!   autodrive, no recording) behind the workshop.
//! - **Signed in through the redirect:** without a session the page goes
//!   to the accounts server's sign-in at once (once: a refused sign-in
//!   is not tried again); with the server's web session (9.2 H6) that is
//!   its one-click "Continue as …". The redirect keeps `open=` and
//!   `return=` (the saved query, [`crate::account`]).
//! - **The scene:** once the account's garage and rider are in (the
//!   existing workshop sync, 4O), the workshop opens – for `mirror`
//!   straight in the changing corner – without the ride window.
//! - **Back to my account:** `return=` is honoured only for this page's
//!   own origin or the accounts server's ([`resolve_return`]); anything
//!   else is refused and reported. The page's control (index.html,
//!   `window.ocw.deepLinkBack()`, or the `account.back` command) waits
//!   until the rider's last change and the garage's actions have reached
//!   the account (a second press leaves at once), then goes there.
//!   Saving is the workshop's own: the rider is a whole-document `PUT`
//!   (last write wins until 9.2.1 P3's revisions).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use bevy::prelude::*;
use ocw_client::account::AccountState;

use crate::session::SessionConfig;

/// Which scene the page opens (`open=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    /// The workshop: the stand, the bikes and parts.
    Workshop,
    /// The changing corner ("dressing room"): the mirror, the character
    /// editor and the kit.
    Mirror,
}

impl Open {
    /// `workshop`, `mirror` (also `dressing-room`).
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "workshop" => Some(Self::Workshop),
            "mirror" | "dressing-room" => Some(Self::Mirror),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Workshop => "workshop",
            Self::Mirror => "mirror",
        }
    }

    /// The console lines that open the scene.
    pub fn commands(self) -> &'static [&'static str] {
        match self {
            Self::Workshop => &["workshop.ride_window off", "workshop open"],
            Self::Mirror => &[
                "workshop.ride_window off",
                "workshop open",
                "workshop mirror",
            ],
        }
    }
}

/// The session of a deep link: nothing to download or ride – no world
/// (reported once in `warnings`), no server, no bots, standing still, no
/// recording. Applied again after the settings (they set autodrive and
/// recording).
pub fn quiet(config: &mut SessionConfig, warnings: Option<&mut Vec<String>>) {
    if let (Some(w), Some(warnings)) = (config.world.take(), warnings) {
        warnings.push(format!(
            "world={}: not loaded – open= opens the workshop without a world",
            w.spec
        ));
    }
    config.world = None;
    config.remote = None;
    config.join_info = None;
    config.bots = 0;
    config.power_w = 0.0;
    config.autodrive = false;
    config.record = false;
}

/// `scheme://host[:port]` of an `https://` URL (or `http://` on the
/// loopback address, development), lower-case, default ports left out;
/// `None` for anything else (another scheme, user info, white space,
/// backslashes, no host).
pub fn origin_of(url: &str) -> Option<String> {
    // A link of an older app names the old port 44433 of our hosts.
    let url = &ocw_worldstore::catalogue::drop_legacy_port(url);
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next()?),
        None => authority.split(':').next().unwrap_or_default().to_owned(),
    };
    let port = authority[host.len()..].strip_prefix(':');
    if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let default = match scheme.as_str() {
        "https" => "443",
        "http" if matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") => "80",
        _ => return None,
    };
    Some(match port {
        Some(p) if p != default => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// `return=` as the page may use it: an address on this page's own
/// origin or on the accounts server's (`issuer`); anything else is
/// refused (an open redirect otherwise).
pub fn resolve_return(
    raw: &str,
    page_origin: &str,
    issuer: Option<&str>,
) -> Result<String, String> {
    let raw = raw.trim();
    let Some(origin) = origin_of(raw) else {
        return Err(format!("return={raw}: refused – not an https:// address"));
    };
    let allowed: Vec<String> = std::iter::once(page_origin)
        .chain(issuer)
        .filter_map(origin_of)
        .collect();
    if allowed.contains(&origin) {
        Ok(raw.to_owned())
    } else {
        Err(format!(
            "return={raw}: refused – only this page's site or the account server's ({})",
            allowed.join(", ")
        ))
    }
}

/// Where the deep link is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The page has no accounts server (`auth=off`, a page without one).
    NoSignIn,
    /// Signing in (the redirect, or a kept session refreshed).
    SignIn,
    /// Signed in: the account's garage and rider on their way.
    Loading,
    /// The scene is open.
    Open,
    /// Back pressed: the last changes on their way to the account.
    Saving,
    /// Going back to the account page.
    Leave,
}

impl Phase {
    pub fn id(self) -> &'static str {
        match self {
            Self::NoSignIn => "no-signin",
            Self::SignIn => "signin",
            Self::Loading => "loading",
            Self::Open => "open",
            Self::Saving => "saving",
            Self::Leave => "leave",
        }
    }
}

/// What the page knows this frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Facts {
    /// The page has an accounts server.
    pub issuer: bool,
    pub signed_in: bool,
    /// A sign-in or a token refresh on its way.
    pub waiting: bool,
    /// The account's garage and rider arrived.
    pub account_ready: bool,
    /// A change not yet at the account (the rider's, a garage action).
    pub unsent: bool,
    /// Presses of *Back to my account* so far.
    pub back_presses: u32,
}

/// What to do this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Nothing,
    SignIn,
    OpenScene,
    Leave,
}

/// The deep link's state.
#[derive(Resource, Debug, Clone)]
pub struct DeepLink {
    pub open: Open,
    /// `return=` as accepted.
    pub back: Option<String>,
    /// Why `return=` was refused.
    pub refused: Option<String>,
    pub phase: Phase,
    /// The page tried its sign-in (or came back from one).
    tried_sign_in: bool,
    /// Frames the account has been ready (the rider is taken a frame
    /// after it arrives).
    ready_frames: u32,
    presses_seen: u32,
    /// The page's presses before this deep link began.
    presses_base: Option<u32>,
    left: bool,
}

impl DeepLink {
    /// `came_back`: the page is the sign-in's redirect (never sent to the
    /// sign-in again by itself).
    pub fn new(open: Open, back: Result<Option<String>, String>, came_back: bool) -> Self {
        let (back, refused) = match back {
            Ok(b) => (b, None),
            Err(e) => (None, Some(e)),
        };
        Self {
            open,
            back,
            refused,
            phase: Phase::SignIn,
            tried_sign_in: came_back,
            ready_frames: 0,
            presses_seen: 0,
            presses_base: None,
            left: false,
        }
    }

    /// One frame: the phase from the facts, and what to do.
    pub fn step(&mut self, f: &Facts) -> Do {
        if f.back_presses > self.presses_seen {
            self.presses_seen = f.back_presses;
            if self.back.is_some() {
                self.phase = if self.phase == Phase::Saving || !f.signed_in || !f.unsent {
                    Phase::Leave
                } else {
                    Phase::Saving
                };
            }
        }
        match self.phase {
            Phase::Leave => {
                if self.left {
                    return Do::Nothing;
                }
                self.left = true;
                return Do::Leave;
            }
            Phase::Saving => {
                if !f.unsent {
                    self.phase = Phase::Leave;
                    self.left = true;
                    return Do::Leave;
                }
                return Do::Nothing;
            }
            Phase::Open => return Do::Nothing,
            _ => {}
        }
        if !f.issuer {
            self.phase = Phase::NoSignIn;
            return Do::Nothing;
        }
        if f.signed_in {
            self.phase = Phase::Loading;
            if f.account_ready {
                self.ready_frames += 1;
                if self.ready_frames >= 2 {
                    self.phase = Phase::Open;
                    return Do::OpenScene;
                }
            } else {
                self.ready_frames = 0;
            }
            return Do::Nothing;
        }
        self.phase = Phase::SignIn;
        self.ready_frames = 0;
        if !f.waiting && !self.tried_sign_in {
            self.tried_sign_in = true;
            return Do::SignIn;
        }
        Do::Nothing
    }

    /// What the page shows beside the control (English, as the app).
    pub fn status(&self) -> &'static str {
        match self.phase {
            Phase::NoSignIn => "Sign-in is off on this page: the workshop needs your account.",
            Phase::SignIn if self.tried_sign_in => "Signing in … (Settings → Account → Sign in)",
            Phase::SignIn => "Signing in …",
            Phase::Loading => "Loading your rider and garage …",
            Phase::Open => "",
            Phase::Saving => "Saving your changes to your account …",
            Phase::Leave => "Back to your account …",
        }
    }

    /// The page's view (`window.ocw.deepLink()`), JSON.
    pub fn json(&self) -> String {
        serde_json::json!({
            "open": self.open.id(),
            "back": self.back,
            "refused": self.refused,
            "phase": self.phase.id(),
            "status": self.status(),
            "label": "Back to my account",
        })
        .to_string()
    }
}

/// Presses of the page's *Back to my account* (`window.ocw.deepLinkBack()`).
static BACK_PRESSES: AtomicU32 = AtomicU32::new(0);
/// [`DeepLink::json`] of the last frame.
static VIEW: Mutex<String> = Mutex::new(String::new());

/// *Back to my account* pressed (the page's control).
pub fn press_back() {
    BACK_PRESSES.fetch_add(1, Ordering::SeqCst);
}

/// The view for the page ("" without a deep link).
pub fn view_json() -> String {
    VIEW.lock().map(|v| v.clone()).unwrap_or_default()
}

pub struct DeepLinkPlugin;

impl Plugin for DeepLinkPlugin {
    fn build(&self, app: &mut App) {
        use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
        app.add_systems(Update, drive);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            clap::Command::new("account.back")
                .about("Back to my account: the account page the workshop was opened from (return=), after the last changes are saved"),
            |world, _| {
                let d = world.get_resource::<DeepLink>().ok_or("not opened from the account page")?;
                let back = d.back.clone().ok_or("no account page to go back to (return=)")?;
                press_back();
                Ok(format!("back to {back} …"))
            },
        ));
    }
}

/// The facts of this frame from the account, the workshop and the rider.
fn facts(world: &World, presses: u32) -> Facts {
    let account = world.get_resource::<crate::account::WebAccount>();
    let state = account.map(|a| a.state.clone());
    let (ready, mut unsent) = match world.get_resource::<crate::workshop::WebWorkshop>() {
        Some(ws) => {
            let i = ws.lock();
            (
                i.synced.is_some() && i.rider.is_some() && !i.rider_busy,
                i.rider_put.is_some() || i.rider_busy,
            )
        }
        None => (false, false),
    };
    let shop = world.get_resource::<ocw_ui::workshop::WorkshopState>();
    unsent |= shop.is_some_and(|s| s.waiting()) || ocw_ui::profiles::rider_unsent(world);
    Facts {
        issuer: account.is_some_and(|a| a.issuer.is_some()),
        signed_in: matches!(state, Some(AccountState::SignedIn { .. })),
        waiting: matches!(state, Some(AccountState::Waiting { .. })),
        account_ready: ready && shop.is_some_and(|s| !s.connecting),
        unsent,
        back_presses: presses,
    }
}

fn drive(world: &mut World) {
    let Some(mut d) = world.get_resource::<DeepLink>().cloned() else {
        return;
    };
    // The page's *Back to my account* is the only Back (the user,
    // 2026-12-01: "there is a double back button, remove the black one").
    if let Some(mut w) = world.get_resource_mut::<ocw_ui::workshop::WorkshopState>()
        && !w.page_back
    {
        w.page_back = true;
    }
    let all = BACK_PRESSES.load(Ordering::SeqCst);
    let base = *d.presses_base.get_or_insert(all);
    let f = facts(world, all.saturating_sub(base));
    let before = d.phase;
    let todo = d.step(&f);
    match todo {
        Do::Nothing => {}
        Do::SignIn => {
            if let Some(mut a) = world.get_resource_mut::<crate::account::WebAccount>() {
                crate::account::start_sign_in(&mut a);
            }
        }
        Do::OpenScene => {
            info!("deep link: opening the {}", d.open.id());
            if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
                for line in d.open.commands() {
                    c.queue(*line);
                }
            }
        }
        Do::Leave => {
            if let Some(back) = &d.back {
                info!("deep link: back to {back}");
                go_to(back);
            }
        }
    }
    if d.phase != before {
        info!("deep link: {} → {}", before.id(), d.phase.id());
    }
    if let Ok(mut v) = VIEW.lock() {
        *v = d.json();
    }
    world.insert_resource(d);
}

#[cfg(target_arch = "wasm32")]
fn go_to(url: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().assign(url);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn go_to(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://ocw.newk.it/id";
    const PAGE: &str = "https://newkit.github.io";

    #[test]
    fn open_values() {
        assert_eq!(Open::parse("workshop"), Some(Open::Workshop));
        assert_eq!(Open::parse(" Mirror "), Some(Open::Mirror));
        assert_eq!(Open::parse("dressing-room"), Some(Open::Mirror));
        assert_eq!(Open::parse("garage"), None);
        assert_eq!(Open::parse(""), None);
        assert_eq!(
            Open::Mirror.commands().last(),
            Some(&"workshop mirror"),
            "straight to the changing corner"
        );
    }

    #[test]
    fn origins() {
        assert_eq!(
            origin_of("https://ocw.newk.it/id/account").as_deref(),
            Some("https://ocw.newk.it")
        );
        assert_eq!(
            origin_of("HTTPS://Ocw.Newk.It:443/x").as_deref(),
            Some("https://ocw.newk.it")
        );
        assert_eq!(
            origin_of("http://127.0.0.1:8080/").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(origin_of("http://[::1]/a").as_deref(), Some("http://[::1]"));
        for bad in [
            "http://evil.example/",
            "javascript:alert(1)",
            "//ocw.newk.it/id/account",
            "/id/account",
            "https://ocw.newk.it@evil.example/",
            "https://user@ocw.newk.it/",
            "https:///path",
            "https://ocw.newk.it:x/",
            "https://ocw.newk.it\\@evil.example/",
            "https://ocw.newk.it /",
            "data:text/html,hi",
        ] {
            assert_eq!(origin_of(bad), None, "{bad}");
        }
    }

    /// `return=` only to this page's site or the account server's.
    #[test]
    fn return_only_to_our_sites() {
        let acc = "https://ocw.newk.it/id/account";
        assert_eq!(resolve_return(acc, PAGE, Some(ISSUER)).as_deref(), Ok(acc));
        assert!(resolve_return("https://newkit.github.io/OCW/?x=1", PAGE, Some(ISSUER)).is_ok());
        // The account server's host on another port is another origin;
        // the old port 44433 of an older link is the same one.
        assert!(resolve_return("https://ocw.newk.it:8443/id/account", PAGE, Some(ISSUER)).is_err());
        assert!(resolve_return("https://ocw.newk.it:44433/id/account", PAGE, Some(ISSUER)).is_ok());
        for bad in [
            "https://evil.example/id/account",
            "https://ocw.newk.it.evil.example/",
            "https://ocw.newk.it@evil.example/",
            "javascript:alert(1)",
            "//evil.example/",
            "http://ocw.newk.it/id/account",
        ] {
            let e = resolve_return(bad, PAGE, Some(ISSUER)).unwrap_err();
            assert!(e.contains("refused"), "{bad}: {e}");
        }
        // Without an accounts server only the page's own site.
        assert!(resolve_return(acc, PAGE, None).is_err());
        // Development: the loopback page and backend.
        assert!(
            resolve_return(
                "http://127.0.0.1:9000/account",
                "http://127.0.0.1:8000",
                Some("http://127.0.0.1:9000")
            )
            .is_ok()
        );
    }

    fn f(signed_in: bool, ready: bool) -> Facts {
        Facts {
            issuer: true,
            signed_in,
            account_ready: ready,
            ..Facts::default()
        }
    }

    /// Signed out: one sign-in; signed in: the scene once the account is
    /// there (a frame later); Back waits for the last change.
    #[test]
    fn the_steps() {
        let back = Ok(Some("https://ocw.newk.it/id/account".to_string()));
        let mut d = DeepLink::new(Open::Mirror, back.clone(), false);
        assert_eq!(d.step(&f(false, false)), Do::SignIn);
        assert_eq!(d.step(&f(false, false)), Do::Nothing, "only once");
        assert_eq!(d.phase, Phase::SignIn);
        assert_eq!(d.step(&f(true, false)), Do::Nothing);
        assert_eq!(d.phase, Phase::Loading);
        assert_eq!(d.step(&f(true, true)), Do::Nothing);
        assert_eq!(d.step(&f(true, true)), Do::OpenScene);
        assert_eq!(d.step(&f(true, true)), Do::Nothing, "opened once");
        assert_eq!(d.phase, Phase::Open);
        // Back with a change on its way: saving, then leave.
        let mut x = f(true, true);
        x.unsent = true;
        x.back_presses = 1;
        assert_eq!(d.step(&x), Do::Nothing);
        assert_eq!(d.phase, Phase::Saving);
        assert!(d.json().contains("\"saving\""));
        x.unsent = false;
        assert_eq!(d.step(&x), Do::Leave);
        assert_eq!(d.step(&x), Do::Nothing, "left once");
        // A second press while saving leaves at once.
        let mut d = DeepLink::new(Open::Workshop, back.clone(), false);
        d.step(&f(true, true));
        d.step(&f(true, true));
        let mut x = f(true, true);
        x.unsent = true;
        x.back_presses = 1;
        d.step(&x);
        x.back_presses = 2;
        assert_eq!(d.step(&x), Do::Leave);
        // Back from the redirect: never sent to the sign-in again.
        let mut d = DeepLink::new(Open::Workshop, back, true);
        assert_eq!(d.step(&f(false, false)), Do::Nothing);
        assert!(d.status().contains("Sign in"));
        // A refresh on its way: wait for it.
        let mut d = DeepLink::new(Open::Workshop, Ok(None), false);
        let mut w = f(false, false);
        w.waiting = true;
        assert_eq!(d.step(&w), Do::Nothing);
        // No accounts server.
        let mut d = DeepLink::new(Open::Workshop, Err("return=x: refused".into()), false);
        assert_eq!(d.step(&Facts::default()), Do::Nothing);
        assert_eq!(d.phase, Phase::NoSignIn);
        // Back without an accepted return= does nothing.
        let x = Facts {
            back_presses: 1,
            ..Facts::default()
        };
        assert_eq!(d.step(&x), Do::Nothing);
        assert!(d.json().contains("refused"));
    }
}

/// The deep link in the browser app's glue (natively: the session's local
/// server, no page): the sign-in is started, the account's garage and
/// rider arrive, the changing corner opens, a jersey colour changes, and
/// *Back to my account* waits until the rider reached the account.
#[cfg(test)]
mod app_tests {
    use bevy::input::touch::TouchInput;
    use bevy::time::TimeUpdateStrategy;
    use ocw_account_api::rider::RiderDoc;
    use ocw_account_api::workshop::{Garage, WorkshopState as AccountWorkshop};
    use ocw_client::account::AccountState;
    use ocw_render::RideView;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_ui::workshop::WorkshopState;
    use ocw_ui::workshop::camera::View;

    use super::*;
    use crate::account::{AccountStart, WebAccount};
    use crate::plugin::WebSessionPlugin;
    use crate::workshop::WebWorkshop;

    const ISSUER: &str = "https://accounts.example.org/id";
    const BACK: &str = "https://accounts.example.org/id/account";

    fn app(query: &str) -> App {
        app_with(
            query,
            AccountStart {
                issuer: Some(ISSUER.into()),
                ..AccountStart::default()
            },
        )
    }

    fn app_with(query: &str, start: AccountStart) -> App {
        let came_back = start.callback.is_some();
        let (config, warnings) = crate::parse_query(query, false);
        assert!(warnings.is_empty(), "{warnings:?}");
        let open = config.open.expect("open=");
        let back = config
            .return_to
            .as_deref()
            .map(|r| resolve_return(r, "https://ride.example.org", Some(ISSUER)))
            .transpose();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .add_message::<AppExit>()
            .add_message::<TouchInput>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .insert_resource(RideView::new(ocw_world::Route::test_hills()))
            .add_plugins(WebSessionPlugin { config })
            .add_plugins((
                crate::settings::WebSettingsPlugin,
                crate::audio::WebAudioPlugin,
                crate::voice::WebVoicePlugin,
            ))
            .add_plugins(crate::ui::WebUiPlugin::default())
            .insert_resource(start)
            .add_plugins(crate::account::WebAccountPlugin)
            .insert_resource(DeepLink::new(open, back, came_back))
            .add_plugins(DeepLinkPlugin);
        app
    }

    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    fn phase(app: &App) -> Phase {
        app.world().resource::<DeepLink>().phase
    }

    fn sign_in(app: &mut App) {
        let mut a = app.world_mut().resource_mut::<WebAccount>();
        a.session = Some(ocw_auth::client::Session {
            issuer: ISSUER.into(),
            client_id: ocw_auth::CLIENT_WEB.into(),
            access_token: "token".into(),
            access_expires_at: i64::MAX / 2,
            refresh_token: None,
            account_id: "acc-bea".into(),
            name: "Bea Climber".into(),
            providers: vec!["password".into()],
        });
        a.state = AccountState::SignedIn {
            name: "Bea Climber".into(),
            providers: vec![],
        };
    }

    fn session(account: &str, name: &str) -> ocw_auth::client::Session {
        ocw_auth::client::Session {
            issuer: ISSUER.into(),
            client_id: ocw_auth::CLIENT_WEB.into(),
            access_token: format!("token-{account}"),
            access_expires_at: i64::MAX / 2,
            refresh_token: Some(format!("refresh-{account}")),
            account_id: account.into(),
            name: name.into(),
            providers: vec!["google".into()],
        }
    }

    fn launched_with_ada_kept() -> App {
        app_with(
            &format!(
                "open=workshop&return={}",
                BACK.replace(':', "%3A").replace('/', "%2F")
            ),
            AccountStart {
                issuer: Some(ISSUER.into()),
                callback: None,
                stored: Some(session("acc-ada", "Ada Rider")),
                code: Some("BCDF-GHJK-LMNP".into()),
            },
        )
    }

    /// The user's report (2026-12-05, spec 9.2 *Sign-in from the account
    /// page*): the browser app kept Ada's sign-in; launched from the
    /// account page where Bea is signed in, it went on as Ada. Now the
    /// launch carries a one-time code: the kept Ada waits – never signed
    /// in, no workshop of hers, no sign-in page – until the code's
    /// session arrives, and Bea replaces her.
    #[test]
    fn launched_from_bea_s_page_with_a_code_the_kept_ada_never_shows() {
        let mut app = launched_with_ada_kept();
        frames(&mut app, 8);
        let a = app.world().resource::<WebAccount>();
        assert!(
            matches!(a.state, AccountState::Waiting { .. }),
            "{:?}",
            a.state
        );
        assert!(crate::workshop::session(app.world()).is_none(), "no Ada");
        assert_eq!(phase(&app), Phase::SignIn);
        assert!(app.world().resource::<WorkshopState>().scene.is_none());
        // The code's answer: Bea.
        app.world()
            .resource::<WebAccount>()
            .answer_for_test(Ok(session("acc-bea", "Bea Climber")));
        frames(&mut app, 3);
        let a = app.world().resource::<WebAccount>();
        assert_eq!(
            a.state,
            AccountState::SignedIn {
                name: "Bea Climber".into(),
                providers: vec![ocw_auth::Provider::Google],
            }
        );
        assert_eq!(
            a.session.as_ref().map(|s| s.account_id.as_str()),
            Some("acc-bea")
        );
        assert_eq!(
            crate::workshop::session(app.world())
                .map(|s| s.2)
                .as_deref(),
            Some("acc-bea")
        );
        assert_eq!(phase(&app), Phase::Loading);
    }

    /// A refused code (used already, expired): the kept Ada ends too, the
    /// plain words are shown, and the deep link asks for a sign-in once.
    #[test]
    fn a_refused_code_ends_the_kept_sign_in_and_says_why() {
        let mut app = launched_with_ada_kept();
        frames(&mut app, 3);
        app.world().resource::<WebAccount>().answer_for_test(Err((
            "This sign-in code was used already or has expired. Make a new one on your account page.",
            true,
        )));
        frames(&mut app, 4);
        let a = app.world().resource::<WebAccount>();
        assert!(a.session.is_none());
        assert!(
            !matches!(a.state, AccountState::SignedIn { .. }),
            "{:?}",
            a.state
        );
        assert!(crate::workshop::session(app.world()).is_none());
        assert_eq!(phase(&app), Phase::SignIn);
        assert_eq!(
            a.message.as_deref(),
            Some("sign-in needs the browser"),
            "the deep link went on to the page's sign-in (natively: no page)"
        );
    }

    /// Spec 9.1.1: `account signin password` is the e-mail sign-in in the
    /// browser too (only google and strava were accepted, 2026-12-06).
    #[test]
    fn signin_password_is_the_e_mail_sign_in() {
        let mut app = app("open=workshop");
        frames(&mut app, 3);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("account signin password");
        frames(&mut app, 2);
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("going to the sign-in"), "{log}");
        assert_eq!(
            app.world().resource::<WebAccount>().state,
            AccountState::Waiting {
                provider: Some(ocw_auth::Provider::Password),
                linking: false,
            }
        );
    }

    /// Settings → Account → *Sign in with a code* (a kiosk or another
    /// device, spec 9.2): the code typed with the keyboard (the row's
    /// command `account code`), Enter starts the exchange.
    #[test]
    fn the_code_typed_in_the_account_menu() {
        use bevy::input::ButtonState;
        use bevy::input::keyboard::{Key, KeyboardInput};
        let mut app = app("open=workshop");
        frames(&mut app, 3);
        assert!(!app.world().resource::<WebAccount>().busy);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("account code");
        frames(&mut app, 2);
        assert!(
            app.world()
                .resource::<ocw_ui::code_entry::CodeEntry>()
                .typing
        );
        for (k, t) in [
            (Key::Character("b".into()), Some("b")),
            (Key::Character("c".into()), Some("c")),
            (Key::Enter, None),
        ] {
            app.world_mut().write_message(KeyboardInput {
                key_code: KeyCode::KeyA,
                logical_key: k,
                state: ButtonState::Pressed,
                text: t.map(Into::into),
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            frames(&mut app, 1);
        }
        frames(&mut app, 1);
        let a = app.world().resource::<WebAccount>();
        assert!(a.busy, "the code's exchange is on its way");
        assert!(
            matches!(a.state, AccountState::Waiting { .. }),
            "{:?}",
            a.state
        );
        assert!(
            !app.world()
                .resource::<ocw_ui::code_entry::CodeEntry>()
                .typing
        );
    }

    /// An account made on the website has no rider yet, and the browser's
    /// rider is the anonymous "Rider" (a reserved name that is never sent):
    /// it takes the account's name and goes to the account, so the
    /// workshop's changes can be saved (found by the end-to-end run).
    #[test]
    fn an_account_without_a_rider_gets_the_riding_rider_under_its_name() {
        let mut app = app("open=workshop");
        frames(&mut app, 3);
        assert_eq!(ocw_ui::profiles::local_rider(app.world()).name, "Rider");
        sign_in(&mut app);
        frames(&mut app, 2);
        {
            let ws = app.world().resource::<WebWorkshop>().clone();
            let mut i = ws.lock();
            i.synced_ok(
                AccountWorkshop {
                    account: "acc-bea".into(),
                    hearts: 3600,
                    garage: Garage::starter("Bea Climber"),
                    ledger: vec![],
                    at: 5,
                },
                5,
            );
            i.rider_arrived(None);
        }
        frames(&mut app, 5);
        let put = app
            .world()
            .resource::<WebWorkshop>()
            .lock()
            .rider_put
            .clone()
            .expect("the rider went to the account");
        assert_eq!(put.name, "Bea Climber");
        assert_eq!(
            ocw_ui::profiles::local_rider(app.world()).name,
            "Bea Climber"
        );
    }

    #[test]
    fn the_dressing_room_signed_in_and_back_to_the_account() {
        let mut app = app(&format!(
            "open=mirror&return={}",
            BACK.replace(':', "%3A").replace('/', "%2F")
        ));
        frames(&mut app, 5);
        // Signed out: the page went to the sign-in (natively: no page).
        assert_eq!(phase(&app), Phase::SignIn);
        assert!(app.world().resource::<WorkshopState>().scene.is_none());
        let riding = ocw_ui::profiles::local_rider(app.world());
        // The redirect came back: signed in as the test rider.
        {
            let mut a = app.world_mut().resource_mut::<WebAccount>();
            a.session = Some(ocw_auth::client::Session {
                issuer: ISSUER.into(),
                client_id: ocw_auth::CLIENT_WEB.into(),
                access_token: "token".into(),
                access_expires_at: i64::MAX / 2,
                refresh_token: None,
                account_id: "acc-ada".into(),
                name: "Ada Rider".into(),
                providers: vec!["google".into()],
            });
            a.state = AccountState::SignedIn {
                name: "Ada Rider".into(),
                providers: vec![ocw_auth::Provider::Google],
            };
        }
        frames(&mut app, 3);
        assert_eq!(phase(&app), Phase::Loading);
        // The account's garage and rider arrive.
        let mut rider = riding.clone();
        rider.name = "Ada Rider".into();
        let doc = RiderDoc {
            name: rider.name.clone(),
            rider: serde_json::to_value(&rider).unwrap(),
            updated_at: 1,
            revision: 1,
        };
        {
            let ws = app.world().resource::<WebWorkshop>().clone();
            let mut i = ws.lock();
            i.synced_ok(
                AccountWorkshop {
                    account: "acc-ada".into(),
                    hearts: 3600,
                    garage: Garage::starter("Ada Rider"),
                    ledger: vec![],
                    at: 5,
                },
                5,
            );
            i.rider_arrived(Some(doc));
        }
        frames(&mut app, 30);
        assert_eq!(phase(&app), Phase::Open);
        assert_eq!(ocw_ui::profiles::local_rider(app.world()).name, "Ada Rider");
        let view = app
            .world()
            .resource::<WorkshopState>()
            .scene
            .as_ref()
            .map(|s| s.view());
        assert!(
            matches!(view, Some(View::Mirror | View::Dress { .. })),
            "the changing corner: {view:?}"
        );
        assert!(!app.world().resource::<WorkshopState>().ride_window);
        // A jersey colour changed, then Back at once: saving first.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("kit.design --jersey #C62828");
        frames(&mut app, 2);
        press_back();
        frames(&mut app, 2);
        assert_eq!(
            phase(&app),
            Phase::Saving,
            "the change is not at the account yet"
        );
        // After the rider's delay the PUT goes; the account answers.
        let mut sent = None;
        for _ in 0..300 {
            app.update();
            let ws = app.world().resource::<WebWorkshop>().clone();
            let mut i = ws.lock();
            if let Some(d) = i.rider_put.take() {
                i.rider_busy = false;
                sent = Some(d.clone());
                i.rider_came(Some(d), ocw_ui::profiles::Arrival::Saved);
                break;
            }
        }
        let sent = sent.expect("the rider went to the account");
        let now = ocw_ui::profiles::local_rider(app.world());
        assert_eq!(sent.rider, serde_json::to_value(&now).unwrap());
        assert_ne!(
            sent.rider,
            serde_json::to_value(&rider).unwrap(),
            "the jersey changed"
        );
        frames(&mut app, 3);
        assert_eq!(phase(&app), Phase::Leave);
        assert!(view_json().contains(BACK) && view_json().contains("\"leave\""));
    }
}
