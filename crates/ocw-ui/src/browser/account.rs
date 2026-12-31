//! Sign-in in the browser (spec §9.1): the same Settings → Account page
//! and `account` command as the desktop, with the browser's redirect flow
//! (authorization code + PKCE S256, `state`, `nonce`, the `iss` check of
//! RFC 9207).
//!
//! - **Sign in**: the page keeps the pending login (state, nonce, PKCE
//!   verifier) and its own query in `sessionStorage` (this tab only) and
//!   goes to the backend; the backend's redirect brings the page back
//!   with `?code=…&state=…`. At the start the page takes its original
//!   query again (the ride's options), puts the original URL back into
//!   the address bar (the code never stays in the history) and exchanges
//!   the code with `fetch()` (CORS: the backend allows the page's origin).
//! - **Tokens** (decided here, a proposal in spec §9.1): the access token
//!   lives in memory (and for remote rides in `sessionStorage`: this tab,
//!   ten minutes); the **refresh token in `localStorage`**, so a signed-in
//!   rider stays signed in across visits. The backend rotates it on every
//!   use and revokes the whole sign-in when an old one comes back (reuse
//!   detection), its idle lifetime is 30 days. A secure HttpOnly cookie
//!   would hide it from scripts, but needs the backend on the page's own
//!   site (B8 hosting is open); the page loads no third-party scripts.
//! - The accounts server ([`page_issuer`], spec 9.2 H3): the page option
//!   `auth=URL` (`auth=off`: none), else the page's `config.json`
//!   `signin` – the public page names the public accounts server,
//!   `https://ocw.newk.it/id` – else that server; without one
//!   sign-in is off and everyone rides anonymously (Phase 10 Q5).
//! - The Account page has one generic *Sign in* (9.1.1, 2026-12-01): the
//!   server's own sign-in page (`/authorize` without `provider`) offers
//!   Google and the e-mail form (later Strava); the server's discovery
//!   only decides whether sign-in is offered at all. Signed in, *Manage
//!   account* opens the server's account page in a new tab.

#[cfg(target_arch = "wasm32")]
use crate::browser::refresh_lock;
use bevy::prelude::*;
use ocw_auth::Provider;
use ocw_auth::client::{self, Callback, PendingLogin, Session};
use ocw_client::account::{AccountInfo, AccountState};
use serde::{Deserialize, Serialize};

/// `sessionStorage`: the sign-in on its way through the backend.
pub const PENDING_KEY: &str = "ocw.account.pending";
/// `localStorage`: the session without its access token.
pub const SESSION_KEY: &str = "ocw.account.session";
/// `sessionStorage`: the access token and its expiry (remote rides).
pub const ACCESS_KEY: &str = "ocw.account.access";

/// A sign-in the page started (kept across the redirect).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLogin {
    pub issuer: String,
    pub login: PendingLogin,
    /// The page's query before it left (the ride's options).
    pub query: String,
    pub linking: bool,
}

/// The URL the browser goes to for a sign-in: the server's `/authorize`
/// with the page as the redirect (no `provider` for the generic sign-in:
/// the server's choice page).
pub fn sign_in_url(issuer: &str, login: &PendingLogin) -> String {
    login.authorize_url(&format!("{issuer}/authorize"), ocw_auth::CLIENT_WEB)
}

/// What the page start found (`lib.rs` → the plugin).
#[derive(Resource, Debug, Clone, Default)]
pub struct AccountStart {
    /// The accounts server (`auth=`).
    pub issuer: Option<String>,
    /// The backend's redirect: the code (or the error) and its login.
    pub callback: Option<(Callback, SavedLogin)>,
    /// The session kept from an earlier visit (no access token).
    pub stored: Option<Session>,
    /// The account page's one-time sign-in code (spec 9.2 *Sign-in from
    /// the account page*: `#signin=CODE`, kept by index.html in this tab's
    /// `sessionStorage`): exchanged at the start; its account replaces
    /// [`Self::stored`].
    pub code: Option<String>,
}

/// `sessionStorage`: the account page's sign-in code until the app takes
/// it (index.html puts it there from `#signin=`).
pub const SIGNIN_KEY: &str = "ocw.account.signin";

/// Which kept sign-in a new one replaces and ends (its refresh token
/// revoked, spec 9.2: the new session replaces any stored account): after
/// a sign-in code always the kept one (a second sign-in of the same
/// account would only linger in its session list), after the page's own
/// sign-in one of another account. Never the new one itself.
pub fn superseded<'a>(old: Option<&'a Session>, new: &Session, code: bool) -> Option<&'a Session> {
    let old = old?;
    old.refresh_token.as_ref()?;
    if old.refresh_token == new.refresh_token {
        return None;
    }
    (code || old.account_id != new.account_id || old.issuer != new.issuer).then_some(old)
}

/// The query to start with and the redirect it answers: a redirect of the
/// backend (state and issuer of the saved login) starts with the saved
/// query; anything else is the page's own query.
pub fn page_start(
    query: &str,
    saved: Option<SavedLogin>,
    page_path: &str,
) -> (String, Option<(Callback, SavedLogin)>) {
    let Some(saved) = saved else {
        return (query.to_owned(), None);
    };
    let q = query.trim_start_matches('?');
    if !q.split('&').any(|p| p.starts_with("state=")) {
        return (query.to_owned(), None);
    }
    match client::parse_callback(
        &format!("{page_path}?{q}"),
        page_path,
        &saved.login,
        &saved.issuer,
    ) {
        Callback::Ignore => (query.to_owned(), None),
        cb => (saved.query.clone(), Some((cb, saved))),
    }
}

/// The `auth=` page option: an `https://` URL (or `http://` on the
/// loopback address, for development).
pub fn issuer_from_query(query: &str) -> Option<String> {
    client::parse_form(query.trim_start_matches('?'))
        .into_iter()
        .find(|(k, _)| k == "auth")
        .map(|(_, v)| v.trim().trim_end_matches('/').to_owned())
        .filter(|v| {
            v.starts_with("https://")
                || v.starts_with("http://127.0.0.1")
                || v.starts_with("http://localhost")
                || v.starts_with("http://[::1]")
        })
}

/// A kept session or login of an older app names the issuer with the old
/// port 44433: it becomes the current issuer (same host, port dropped;
/// `ocw_client::public::migrate_issuer`), the tokens unchanged – the server
/// checks the refresh token (spec 11.6).
pub fn migrate_session(mut s: Session) -> Session {
    s.issuer = ocw_client::public::migrate_issuer(&s.issuer);
    s
}

/// The accounts server of the page (spec 9.2 H3): `auth=` (a URL, or
/// `off` / `none` for none), else the page's own (`config.json`'s
/// `signin`, `ocw-web`'s `PageConfig::account_server`).
pub fn page_issuer(query: &str, page_default: Option<&str>) -> Option<String> {
    let auth = client::parse_form(query.trim_start_matches('?'))
        .into_iter()
        .find(|(k, _)| k == "auth")
        .map(|(_, v)| v.trim().to_ascii_lowercase());
    if matches!(auth.as_deref(), Some("off" | "none")) {
        return None;
    }
    issuer_from_query(query)
        .or_else(|| page_default.map(|s| s.trim_end_matches('/').to_owned()))
        .map(|i| ocw_client::public::migrate_issuer(&i))
}

/// What `localStorage` keeps: the session without the access token.
pub fn stored(s: &Session) -> Session {
    Session {
        access_token: String::new(),
        access_expires_at: 0,
        ..s.clone()
    }
}

/// The page's state of the sign-in.
#[derive(Resource, Debug, Default)]
pub struct WebAccount {
    pub issuer: Option<String>,
    pub session: Option<Session>,
    pub state: AccountState,
    pub message: Option<String>,
    /// The providers the server offers (its discovery; `None`: not known).
    pub providers: Option<Vec<Provider>>,
    /// Answers of the page's `fetch()` calls, handled next frame.
    events: std::sync::Arc<std::sync::Mutex<Vec<Event>>>,
    /// A token call is on its way.
    #[doc(hidden)]
    pub busy: bool,
}

#[derive(Debug)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
enum Event {
    Session(Session),
    /// A refresh under the lock: the session is already in `localStorage`
    /// (written before this reached the page; never written again, a
    /// slower event must not put an older token back).
    Refreshed(Session),
    /// The kept sign-in is gone or another account's (another tab): this
    /// page ends its own session, the storage stays as it is.
    Dropped(String),
    /// The page came back from the back/forward cache: what the storage
    /// holds now (`None`: no sign-in).
    Restored(Option<Session>),
    Failed {
        message: String,
        sign_out: bool,
    },
    SignedOut,
    /// The server's discovery: the providers it offers.
    Providers(Vec<Provider>),
}

impl WebAccount {
    pub fn info(&self) -> AccountInfo {
        AccountInfo {
            issuer: self.issuer.clone(),
            state: self.state.clone(),
            message: self.message.clone(),
            providers: self.providers.clone(),
            code_typing: None,
        }
    }

    /// The backend's answer as the page's `fetch()` would bring it
    /// (tests): a session, or a refusal (`sign_out`: the kept one ends).
    #[doc(hidden)]
    pub fn answer_for_test(&self, answer: Result<Session, (&str, bool)>) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(match answer {
                Ok(s) => Event::Session(s),
                Err((m, sign_out)) => Event::Failed {
                    message: m.into(),
                    sign_out,
                },
            });
    }

    fn signed_in_state(&self) -> AccountState {
        match &self.session {
            Some(s) => AccountState::SignedIn {
                name: s.name.clone(),
                providers: s
                    .providers
                    .iter()
                    .filter_map(|p| Provider::parse(p))
                    .collect(),
            },
            None => AccountState::SignedOut,
        }
    }
}

pub struct WebAccountPlugin;

impl Plugin for WebAccountPlugin {
    fn build(&self, app: &mut App) {
        use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
        let start = app
            .world()
            .get_resource::<AccountStart>()
            .cloned()
            .unwrap_or_default();
        let account = WebAccount {
            issuer: start.issuer.clone(),
            session: start.stored.clone(),
            state: if start.stored.is_some() {
                AccountState::Waiting {
                    provider: None,
                    linking: false,
                }
            } else {
                AccountState::SignedOut
            },
            ..WebAccount::default()
        };
        app.insert_resource(account)
            .add_systems(Startup, begin)
            .add_systems(Update, update);
        let provider = || clap::Arg::new("provider").value_parser(["google", "strava"]);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            clap::Command::new("account")
                .about("Sign in at the account server's page (spec 9.1): status, signin, manage, link, unlink, signout")
                .subcommand(clap::Command::new("status"))
                .subcommand(clap::Command::new("signin").arg(clap::Arg::new("provider").value_parser(["google", "strava", "password"])).arg(
                    clap::Arg::new("code").long("code").action(clap::ArgAction::SetTrue),
                ))
                .subcommand(clap::Command::new("manage").about("Open the account server's account page in a new tab"))
                .subcommand(clap::Command::new("link").arg(provider().required(true)))
                .subcommand(clap::Command::new("unlink").arg(provider().required(true)))
                .subcommand(clap::Command::new("signout"))
                .subcommand(clap::Command::new("refresh").about("Refresh the sign-in now (under the one-at-a-time lock, spec 9.1)"))
                .subcommand(clap::Command::new("cancel"))
                .subcommand(
                    clap::Command::new("code")
                        .about("Sign in with the account page's one-time code (spec 9.2); without CODE: type it in Settings → Account")
                        .arg(clap::Arg::new("CODE")),
                ),
            |world, m| {
                // The account page's one-time code (spec 9.2).
                if let Some(("code", sub)) = m.subcommand() {
                    if world.resource::<WebAccount>().issuer.is_none() {
                        return Err("sign-in is not set up on this page (page option auth=URL)".into());
                    }
                    return match sub.get_one::<String>("CODE") {
                        Some(c) => {
                            let mut a = world.resource_mut::<WebAccount>();
                            if sign_in_with_code(&mut a, c) {
                                Ok("signing in with the code …".into())
                            } else {
                                Err("a sign-in is already on its way".into())
                            }
                        }
                        None => {
                            let mut e = world
                                .get_resource_mut::<crate::code_entry::CodeEntry>()
                                .ok_or("no menu to type the code in")?;
                            e.start();
                            Ok("type the sign-in code: Enter signs in, Esc cancels".into())
                        }
                    };
                }
                let p = |m: &clap::ArgMatches| m.get_one::<String>("provider").and_then(|p| Provider::parse(p));
                let mut a = world.resource_mut::<WebAccount>();
                if a.issuer.is_none() && !matches!(m.subcommand(), None | Some(("status", _))) {
                    return Err("sign-in is not set up on this page (page option auth=URL)".into());
                }
                match m.subcommand() {
                    None | Some(("status", _)) => Ok(a.info().status()),
                    Some(("signin", sub)) => {
                        if sub.get_flag("code") {
                            return Err("in the browser, use `account signin` (the account server's page)".into());
                        }
                        a.state = AccountState::Waiting {
                            provider: p(sub),
                            linking: false,
                        };
                        go(&mut a, p(sub), false);
                        Ok("going to the sign-in …".into())
                    }
                    Some(("manage", _)) => {
                        let url = a.info().manage_url().ok_or("sign-in is off")?;
                        open_tab(&url);
                        Ok(format!("opening {url} in a new tab …"))
                    }
                    Some(("link", sub)) => {
                        let pr = p(sub).ok_or("which provider?")?;
                        if a.session.is_none() {
                            return Err("sign in first".into());
                        }
                        a.state = AccountState::Waiting {
                            provider: Some(pr),
                            linking: true,
                        };
                        go(&mut a, Some(pr), true);
                        Ok(format!("going to the {pr} sign-in to link it …"))
                    }
                    Some(("unlink", sub)) => {
                        let pr = p(sub).ok_or("which provider?")?;
                        unlink(&mut a, pr);
                        Ok(format!("unlinking {pr} …"))
                    }
                    Some(("signout", _)) => {
                        sign_out(&mut a);
                        Ok("signed out".into())
                    }
                    Some(("refresh", _)) => {
                        if a.session.is_none() {
                            return Err("not signed in".into());
                        }
                        if a.busy {
                            return Err("a token call is on its way".into());
                        }
                        refresh(&mut a);
                        Ok("refreshing …".into())
                    }
                    Some(("cancel", _)) => {
                        a.state = a.signed_in_state();
                        Ok("cancelled".into())
                    }
                    Some((other, _)) => Err(format!("unknown subcommand {other}")),
                }
            },
        ));
    }
}

/// At the start: the redirect's code is exchanged, a kept session
/// refreshed.
fn begin(start: Option<Res<AccountStart>>, mut a: ResMut<WebAccount>) {
    let Some(start) = start else {
        return;
    };
    providers(&mut a);
    watch_restore(&a);
    // Launched from the account page with a one-time sign-in code (spec
    // 9.2): its account, not the kept one – which waits (never refreshed
    // or shown) and ends when the code's session comes.
    if let Some(code) = &start.code
        && start.callback.is_none()
    {
        info!("account: launched from the account page with a sign-in code");
        sign_in_with_code(&mut a, code);
        return;
    }
    match &start.callback {
        Some((Callback::Code(code), saved)) => {
            a.state = AccountState::Waiting {
                provider: saved.login.provider,
                linking: saved.linking,
            };
            exchange(&mut a, code.clone(), saved.clone());
        }
        Some((Callback::Denied(why), _)) => {
            a.state = a.signed_in_state();
            a.message = Some(format!("Not signed in: {why}"));
            if a.session.is_some() {
                refresh(&mut a);
            }
        }
        _ if a.session.is_some() => refresh(&mut a),
        _ => {}
    }
}

/// Signs in with a one-time sign-in code of the account page (spec 9.2:
/// from the launch link, or typed under Settings → Account → *Sign in
/// with a code*): the app waits for the answer; the code's session
/// replaces the kept one (revoked); a refused code ends the kept one too
/// – a launch from the account page never goes on as another account –
/// and says why. `false`: no accounts server, or a call on its way.
pub fn sign_in_with_code(a: &mut WebAccount, code: &str) -> bool {
    if a.issuer.is_none() || a.busy || code.trim().is_empty() {
        return false;
    }
    a.state = AccountState::Waiting {
        provider: None,
        linking: false,
    };
    a.message = None;
    // The call takes the kept session along (to end it); from now on
    // nothing in the app uses it.
    exchange_signin_code(a, code.trim().to_owned());
    a.session = None;
    true
}

/// Starts the generic sign-in at the page's accounts server (the deep
/// link's, spec 9.2.1 P6: the server's page, one click with its web
/// session). `false`: no server, or a token call on its way.
pub fn start_sign_in(a: &mut WebAccount) -> bool {
    if a.issuer.is_none() || a.busy {
        return false;
    }
    a.state = AccountState::Waiting {
        provider: None,
        linking: false,
    };
    go(a, None, false);
    true
}

/// Handles the answers, refreshes the access token before it expires and
/// shows the state on the Account page.
fn update(
    mut a: ResMut<WebAccount>,
    menu: Option<ResMut<crate::menu::AccountMenu>>,
    entry: Option<ResMut<crate::code_entry::CodeEntry>>,
) {
    let events: Vec<Event> =
        std::mem::take(&mut *a.events.lock().unwrap_or_else(|e| e.into_inner()));
    for e in events {
        if let Event::Providers(p) = e {
            a.providers = Some(p);
            continue;
        }
        if let Event::Restored(_) = &e {
            let Event::Restored(stored) = e else {
                unreachable!()
            };
            if !a.busy {
                apply_restored(&mut a, stored);
            }
            continue;
        }
        a.busy = false;
        match e {
            Event::Providers(_) => {}
            Event::Refreshed(s) => {
                info!(account = %s.account_id, "account: refreshed");
                keep_tab(&s);
                a.session = Some(s);
                a.message = None;
                a.state = a.signed_in_state();
            }
            Event::Dropped(message) => {
                warn!("account: {message}");
                a.session = None;
                a.state = AccountState::SignedOut;
                a.message = Some(message);
            }
            Event::Restored(_) => {}
            Event::Session(s) => {
                info!(account = %s.account_id, "signed in as {}", s.name);
                keep(&s);
                a.session = Some(s);
                a.message = None;
                a.state = a.signed_in_state();
            }
            Event::Failed { message, sign_out } => {
                warn!("account: {message}");
                if sign_out {
                    a.session = None;
                    forget();
                }
                a.message = Some(message);
                a.state = a.signed_in_state();
            }
            Event::SignedOut => {
                a.session = None;
                a.state = AccountState::SignedOut;
                a.message = Some("Signed out.".into());
            }
        }
    }
    if !a.busy
        && let Some(s) = &a.session
        && matches!(a.state, AccountState::SignedIn { .. })
        && s.needs_refresh(now_s())
    {
        refresh(&mut a);
    }
    // Settings → Account → *Sign in with a code* (spec 9.2): Enter signs
    // in with the typed code, Esc drops it.
    let mut typing = None;
    if let Some(mut e) = entry {
        match e.take_end() {
            Some(crate::join::FieldEnd::Enter) => {
                let code = e.text().to_owned();
                e.cancel();
                sign_in_with_code(&mut a, &code);
            }
            Some(crate::join::FieldEnd::Escape) => e.cancel(),
            None => {}
        }
        typing = e.shown();
    }
    if let Some(mut menu) = menu {
        let mut info = a.info();
        info.code_typing = typing;
        if menu.0 != info {
            menu.0 = info;
        }
    }
}

/// A page out of the bfcache holds the token it had when it left, which
/// another load may have rotated since: it takes the stored session (the
/// same account) or ends its own when the sign-in is gone.
fn apply_restored(a: &mut WebAccount, stored: Option<Session>) {
    let Some(own) = a.session.as_ref() else {
        return;
    };
    match stored {
        Some(n) if n.account_id == own.account_id && n.issuer == own.issuer => {
            if n.refresh_token != own.refresh_token {
                // The access token comes with the next refresh (or the
                // shared pair under the lock).
                let mut n = n;
                n.access_token = own.access_token.clone();
                n.access_expires_at = own.access_expires_at;
                a.session = Some(n);
            }
        }
        _ => {
            a.session = None;
            a.state = AccountState::SignedOut;
            a.message = Some("Signed out in another tab.".into());
        }
    }
}

fn now_s() -> i64 {
    crate::browser::unix_now_s()
}

#[cfg(not(target_arch = "wasm32"))]
mod net {
    //! Natively (the tests) there is no page: nothing is sent.
    use super::*;

    pub fn open_tab(_: &str) {}
    pub fn go(a: &mut WebAccount, _: Option<Provider>, _: bool) {
        a.message = Some("sign-in needs the browser".into());
    }
    pub fn exchange(_: &mut WebAccount, _: String, _: SavedLogin) {}
    pub fn exchange_signin_code(a: &mut WebAccount, _: String) {
        a.busy = true;
    }
    pub fn providers(_: &mut WebAccount) {}
    pub fn refresh(_: &mut WebAccount) {}
    pub fn unlink(_: &mut WebAccount, _: Provider) {}
    pub fn sign_out(a: &mut WebAccount) {
        a.session = None;
        a.state = AccountState::SignedOut;
    }
    pub fn keep(_: &Session) {}
    pub fn keep_tab(_: &Session) {}
    pub fn forget() {}
    pub fn watch_restore(_: &WebAccount) {}
}

#[cfg(target_arch = "wasm32")]
mod net {
    //! The page's side: storage, navigation and `fetch()`.
    use super::*;
    use ocw_account_api::once::ANSWER_S;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    fn window() -> Option<web_sys::Window> {
        web_sys::window()
    }

    pub fn session_get(key: &str) -> Option<String> {
        window()?.session_storage().ok()??.get_item(key).ok()?
    }

    pub fn session_set(key: &str, value: &str) {
        if let Some(s) = window().and_then(|w| w.session_storage().ok().flatten()) {
            let _ = s.set_item(key, value);
        }
    }

    pub fn session_remove(key: &str) {
        if let Some(s) = window().and_then(|w| w.session_storage().ok().flatten()) {
            let _ = s.remove_item(key);
        }
    }

    fn local() -> Option<web_sys::Storage> {
        window()?.local_storage().ok()?
    }

    /// Keeps the session: the refresh token (and the access token it came
    /// with, for another load that finds the token rotated) in
    /// `localStorage`, the access token in this tab.
    pub fn keep(s: &Session) {
        if let Some(l) = local() {
            if let Ok(json) = serde_json::to_string(&stored(s)) {
                let _ = l.set_item(SESSION_KEY, &json);
            }
            match refresh_lock::Shared::of(s).and_then(|x| serde_json::to_string(&x).ok()) {
                Some(json) => {
                    let _ = l.set_item(refresh_lock::SHARED_KEY, &json);
                }
                None => {
                    let _ = l.remove_item(refresh_lock::SHARED_KEY);
                }
            }
        }
        keep_tab(s);
    }

    /// The access token of this tab only.
    pub fn keep_tab(s: &Session) {
        session_set(
            ACCESS_KEY,
            &format!("{} {}", s.access_expires_at, s.access_token),
        );
    }

    pub fn forget() {
        if let Some(l) = local() {
            let _ = l.remove_item(SESSION_KEY);
            let _ = l.remove_item(refresh_lock::SHARED_KEY);
        }
        session_remove(ACCESS_KEY);
    }

    fn shared_session() -> Option<refresh_lock::Shared> {
        serde_json::from_str(&local()?.get_item(refresh_lock::SHARED_KEY).ok()??).ok()
    }

    fn now_ms() -> i64 {
        web_sys::js_sys::Date::now() as i64
    }

    async fn sleep_ms(ms: i32) {
        let p = web_sys::js_sys::Promise::new(&mut |resolve, _| {
            if let Some(w) = window() {
                let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            }
        });
        let _ = JsFuture::from(p).await;
    }

    /// Runs `f` as the only refresh of this origin (all tabs and loads):
    /// the Web Locks API where there is one, else a timestamped entry in
    /// `localStorage` (taken, checked again after a short wait, dropped
    /// after 15 s).
    async fn with_lock<F>(f: F) -> Event
    where
        F: std::future::Future<Output = Event> + 'static,
    {
        use web_sys::js_sys::{Function, Reflect};
        let locks = window()
            .and_then(|w| Reflect::get(&w, &"navigator".into()).ok())
            .and_then(|n| Reflect::get(&n, &"locks".into()).ok())
            .filter(|l| l.is_object());
        let request = locks.as_ref().and_then(|l| {
            Reflect::get(l, &"request".into())
                .ok()
                .and_then(|r| r.dyn_into::<Function>().ok())
        });
        if let (Some(locks), Some(request)) = (locks, request) {
            let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
            let out = slot.clone();
            let cb = wasm_bindgen::closure::Closure::once_into_js(
                move |_lock: wasm_bindgen::JsValue| {
                    wasm_bindgen_futures::future_to_promise(async move {
                        *out.borrow_mut() = Some(f.await);
                        Ok(wasm_bindgen::JsValue::UNDEFINED)
                    })
                },
            );
            if let Ok(p) = request.call2(&locks, &refresh_lock::LOCK_NAME.into(), &cb)
                && let Ok(p) = p.dyn_into::<web_sys::js_sys::Promise>()
            {
                let _ = JsFuture::from(p).await;
            }
            let e = slot.borrow_mut().take();
            return e.unwrap_or(Event::Failed {
                message: "the sign-in could not be refreshed".into(),
                sign_out: false,
            });
        }
        // The fallback.
        let me = random_key();
        let mut waited = 0;
        loop {
            let entry = local_get(refresh_lock::LOCK_KEY);
            let parsed = entry.as_deref().and_then(refresh_lock::parse_lock_entry);
            if refresh_lock::lock_free(parsed, &me, now_ms()) {
                local_set(
                    refresh_lock::LOCK_KEY,
                    &refresh_lock::lock_entry(&me, now_ms()),
                );
                sleep_ms(60).await;
                let now = local_get(refresh_lock::LOCK_KEY);
                if now
                    .as_deref()
                    .and_then(refresh_lock::parse_lock_entry)
                    .is_some_and(|(o, _)| o == me)
                {
                    break;
                }
            }
            sleep_ms(100).await;
            waited += 100;
            if waited > refresh_lock::LOCK_TTL_MS as i32 + 2_000 {
                break;
            }
        }
        let e = f.await;
        if local_get(refresh_lock::LOCK_KEY)
            .as_deref()
            .and_then(refresh_lock::parse_lock_entry)
            .is_some_and(|(o, _)| o == me)
            && let Some(l) = local()
        {
            let _ = l.remove_item(refresh_lock::LOCK_KEY);
        }
        e
    }

    /// Refreshes the sign-in under the lock: the storage is read again
    /// first (another tab may have rotated the token), the new refresh
    /// token is written before the new access token is used.
    async fn refresh_locked(own: Session) -> Event {
        let stored = stored_session();
        let shared = shared_session();
        match refresh_lock::decide(&own, stored.as_ref(), shared.as_ref(), now_s()) {
            refresh_lock::Decision::UseStored(s) => Event::Refreshed(s),
            refresh_lock::Decision::Dropped(why) => Event::Dropped(why.into()),
            refresh_lock::Decision::Refresh(s) => {
                let rt = s.refresh_token.clone().unwrap_or_default();
                let form = client::refresh_form(&s.client_id, &rt);
                match call("POST", &format!("{}/token", s.issuer), Some(&form), None).await {
                    Ok((status, body)) => match client::parse_token_response(status, &body) {
                        Ok(t) => match Session::from_response(
                            &t,
                            now_s(),
                            &s.issuer,
                            &s.client_id,
                            None,
                            Some(&s),
                        ) {
                            Ok(n) => {
                                keep(&n);
                                Event::Refreshed(n)
                            }
                            Err(m) => Event::Failed {
                                message: m,
                                sign_out: true,
                            },
                        },
                        Err(client::TokenError::InvalidGrant(m)) => {
                            // Someone may have rotated it while this call
                            // was on its way (no lock): then the stored
                            // sign-in stays.
                            let moved = stored_session()
                                .is_some_and(|k| k.refresh_token.as_deref() != Some(rt.as_str()));
                            Event::Failed {
                                message: format!("Your sign-in ended ({m}): sign in again."),
                                sign_out: !moved,
                            }
                        }
                        Err(e) => Event::Failed {
                            message: e.to_string(),
                            sign_out: false,
                        },
                    },
                    // Offline: keep the session, try again later.
                    Err(m) => Event::Failed {
                        message: m,
                        sign_out: false,
                    },
                }
            }
        }
    }

    /// A page restored from the bfcache (`pageshow`, `persisted`) reads the
    /// storage again before it refreshes anything.
    pub fn watch_restore(a: &WebAccount) {
        let events = a.events.clone();
        let cb = wasm_bindgen::closure::Closure::<dyn FnMut(wasm_bindgen::JsValue)>::new(
            move |ev: wasm_bindgen::JsValue| {
                let persisted = web_sys::js_sys::Reflect::get(&ev, &"persisted".into())
                    .ok()
                    .and_then(|p| p.as_bool())
                    .unwrap_or(false);
                if persisted {
                    events
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Event::Restored(stored_session()));
                }
            },
        );
        if let Some(w) = window() {
            let _ = w.add_event_listener_with_callback("pageshow", cb.as_ref().unchecked_ref());
        }
        cb.forget();
    }

    /// The session kept in `localStorage`.
    pub fn stored_session() -> Option<Session> {
        let old: Session = serde_json::from_str(&local()?.get_item(SESSION_KEY).ok()??).ok()?;
        let s = super::migrate_session(old.clone());
        if s.issuer != old.issuer {
            keep(&s);
        }
        Some(s)
    }

    /// A still valid access token of this tab (for a remote ride's hello).
    pub fn tab_access_token() -> Option<String> {
        let v = session_get(ACCESS_KEY)?;
        let (exp, token) = v.split_once(' ')?;
        (exp.parse::<i64>().ok()? > now_s() + 30).then(|| token.to_owned())
    }

    fn random96() -> [u8; 96] {
        let mut b = [0u8; 96];
        if let Some(c) = window().and_then(|w| w.crypto().ok()) {
            let _ = c.get_random_values_with_u8_array(&mut b);
        }
        b
    }

    /// The page's own URL without its query (the redirect URI).
    pub fn page_url() -> (String, String) {
        let l = window().map(|w| w.location());
        let origin = l.as_ref().and_then(|l| l.origin().ok()).unwrap_or_default();
        let path = l
            .as_ref()
            .and_then(|l| l.pathname().ok())
            .unwrap_or_else(|| "/".into());
        (format!("{origin}{path}"), path)
    }

    /// The address's fragment (`#…`), if any.
    pub fn hash() -> Option<String> {
        window()?.location().hash().ok().filter(|h| !h.is_empty())
    }

    /// Puts `url` into the address bar without loading it.
    pub fn replace_url(url: &str) {
        if let Some(h) = window().and_then(|w| w.history().ok()) {
            let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(url));
        }
    }

    /// Ends a request that gets no answer for [`ANSWER_S`]; the timer goes
    /// with it.
    struct Limit {
        ctl: web_sys::AbortController,
        window: web_sys::Window,
        timer: i32,
        _abort: wasm_bindgen::closure::Closure<dyn FnMut()>,
    }

    impl Limit {
        fn new(window: &web_sys::Window) -> Result<Self, wasm_bindgen::JsValue> {
            let ctl = web_sys::AbortController::new()?;
            let c = ctl.clone();
            let abort = wasm_bindgen::closure::Closure::new(move || c.abort());
            let timer = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                abort.as_ref().unchecked_ref(),
                (ANSWER_S * 1000) as i32,
            )?;
            Ok(Self {
                ctl,
                window: window.clone(),
                timer,
                _abort: abort,
            })
        }
    }

    impl Drop for Limit {
        fn drop(&mut self) {
            self.window.clear_timeout_with_handle(self.timer);
        }
    }

    /// `(status, body)`; `Err`: no whole answer within [`ANSWER_S`], or none
    /// at all.
    async fn send(
        w: &web_sys::Window,
        url: &str,
        init: &web_sys::RequestInit,
    ) -> Result<(u16, String), String> {
        let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
        let limit = Limit::new(w).map_err(js)?;
        init.set_signal(Some(&limit.ctl.signal()));
        let req = web_sys::Request::new_with_str_and_init(url, init).map_err(js)?;
        let resp: web_sys::Response = JsFuture::from(w.fetch_with_request(&req))
            .await
            .map_err(|_| "the account server cannot be reached".to_string())?
            .dyn_into()
            .map_err(js)?;
        let status = resp.status();
        let text = JsFuture::from(resp.text().map_err(js)?)
            .await
            .map_err(js)?
            .as_string()
            .unwrap_or_default();
        Ok((status, text))
    }

    async fn call(
        method: &str,
        url: &str,
        body: Option<&str>,
        bearer: Option<&str>,
    ) -> Result<(u16, String), String> {
        let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
        let w = window().ok_or("no window")?;
        let init = web_sys::RequestInit::new();
        init.set_method(method);
        let headers = web_sys::Headers::new().map_err(js)?;
        if body.is_some() {
            headers
                .set("content-type", "application/x-www-form-urlencoded")
                .map_err(js)?;
        }
        if let Some(t) = bearer {
            headers
                .set("authorization", &format!("Bearer {t}"))
                .map_err(js)?;
        }
        init.set_headers(&headers);
        if let Some(b) = body {
            init.set_body(&wasm_bindgen::JsValue::from_str(b));
        }
        send(&w, url, &init).await
    }

    /// A JSON call of the account's API (the workshop, spec 14 Phase 4,
    /// 4O): `(status, body)`, `Err` when the backend cannot be reached.
    pub async fn call_json(
        method: &str,
        url: &str,
        body: Option<&str>,
        bearer: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(u16, String), String> {
        call_json_if_match(method, url, body, bearer, idempotency_key, None).await
    }

    /// [`call_json`] with an `If-Match` (the rider's revision, spec 9.2.1
    /// P3).
    pub async fn call_json_if_match(
        method: &str,
        url: &str,
        body: Option<&str>,
        bearer: &str,
        idempotency_key: Option<&str>,
        if_match: Option<&str>,
    ) -> Result<(u16, String), String> {
        let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
        let w = window().ok_or("no window")?;
        let init = web_sys::RequestInit::new();
        init.set_method(method);
        let headers = web_sys::Headers::new().map_err(js)?;
        headers
            .set("authorization", &format!("Bearer {bearer}"))
            .map_err(js)?;
        if let Some(b) = body {
            headers
                .set("content-type", "application/json")
                .map_err(js)?;
            init.set_body(&wasm_bindgen::JsValue::from_str(b));
        }
        if let Some(k) = idempotency_key {
            headers.set("idempotency-key", k).map_err(js)?;
        }
        if let Some(m) = if_match {
            headers.set("if-match", m).map_err(js)?;
        }
        init.set_headers(&headers);
        send(&w, url, &init).await
    }

    /// A value kept in the page's `localStorage`.
    pub fn local_get(key: &str) -> Option<String> {
        local()?.get_item(key).ok()?
    }

    /// Keeps a value in the page's `localStorage`.
    pub fn local_set(key: &str, value: &str) {
        if let Some(l) = local() {
            let _ = l.set_item(key, value);
        }
    }

    /// 128 random bits as hex (an idempotency key).
    pub fn random_key() -> String {
        let mut b = [0u8; 16];
        if let Some(c) = window().and_then(|w| w.crypto().ok()) {
            let _ = c.get_random_values_with_u8_array(&mut b);
        }
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Opens `url` in a new tab (the account page; the ride stays).
    pub fn open_tab(url: &str) {
        if let Some(w) = window() {
            let _ = w.open_with_url_and_target(url, "_blank");
        }
    }

    /// Saves the login and goes to the backend (with a link ticket first
    /// when linking).
    pub fn go(a: &mut WebAccount, provider: Option<Provider>, linking: bool) {
        let Some(issuer) = a.issuer.clone() else {
            return;
        };
        let (redirect, _) = page_url();
        let mut login = PendingLogin::new(&random96(), &redirect, provider);
        let query = window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        let bearer = a.session.as_ref().map(|s| s.access_token.clone());
        let events = a.events.clone();
        a.busy = true;
        wasm_bindgen_futures::spawn_local(async move {
            let fail = |m: String| {
                events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Event::Failed {
                        message: m,
                        sign_out: false,
                    })
            };
            if linking {
                let form = client::form(&[("code_challenge", &login.challenge())]);
                match call(
                    "POST",
                    &format!("{issuer}/account/link"),
                    Some(&form),
                    bearer.as_deref(),
                )
                .await
                {
                    Ok((200, body)) => {
                        match serde_json::from_str::<ocw_auth::oidc::LinkTicket>(&body) {
                            Ok(t) => login.link_ticket = Some(t.link_ticket),
                            Err(e) => return fail(e.to_string()),
                        }
                    }
                    Ok((s, _)) => return fail(format!("linking refused (HTTP {s})")),
                    Err(e) => return fail(e),
                }
            }
            let saved = SavedLogin {
                issuer: issuer.clone(),
                login,
                query,
                linking,
            };
            match serde_json::to_string(&saved) {
                Ok(json) => session_set(PENDING_KEY, &json),
                Err(e) => return fail(e.to_string()),
            }
            let url = super::sign_in_url(&issuer, &saved.login);
            if let Some(w) = window() {
                let _ = w.location().assign(&url);
            }
        });
    }

    /// Asks the server which providers it offers (its discovery; CORS
    /// for the page's origin). Unanswered: every provider stays offered.
    pub fn providers(a: &mut WebAccount) {
        let Some(issuer) = a.issuer.clone() else {
            return;
        };
        let events = a.events.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let url = format!("{issuer}/.well-known/openid-configuration");
            if let Ok((200, body)) = call("GET", &url, None, None).await
                && let Ok(d) = serde_json::from_str::<ocw_auth::oidc::Discovery>(&body)
                && d.issuer == issuer
            {
                events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Event::Providers(d.ocw_providers));
            }
        });
    }

    pub fn exchange(a: &mut WebAccount, code: String, saved: SavedLogin) {
        let events = a.events.clone();
        let old = a.session.clone();
        a.busy = true;
        wasm_bindgen_futures::spawn_local(async move {
            let form = saved.login.code_form(ocw_auth::CLIENT_WEB, &code);
            let r = call(
                "POST",
                &format!("{}/token", saved.issuer),
                Some(&form),
                None,
            )
            .await;
            let e = match r {
                Ok((status, body)) => match client::parse_token_response(status, &body) {
                    Ok(t) => match Session::from_response(
                        &t,
                        now_s(),
                        &saved.issuer,
                        ocw_auth::CLIENT_WEB,
                        Some(&saved.login.nonce),
                        None,
                    ) {
                        Ok(s) => Event::Session(s),
                        Err(m) => Event::Failed {
                            message: m,
                            sign_out: false,
                        },
                    },
                    Err(e) => Event::Failed {
                        message: e.to_string(),
                        sign_out: false,
                    },
                },
                Err(m) => Event::Failed {
                    message: m,
                    sign_out: false,
                },
            };
            if let (Event::Session(s), Some(o)) = (&e, &old)
                && let Some(gone) = super::superseded(Some(o), s, false)
            {
                revoke(gone).await;
            }
            events.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        });
    }

    /// Ends a kept sign-in at the backend (best effort: offline, its
    /// refresh token runs out by itself).
    async fn revoke(s: &Session) {
        if let Some(rt) = &s.refresh_token {
            let form = client::revoke_form(&s.client_id, rt);
            let _ = call("POST", &format!("{}/revoke", s.issuer), Some(&form), None).await;
        }
    }

    /// The account page's one-time sign-in code at `/token` (spec 9.2):
    /// the new session replaces the kept one (revoked); refused, the kept
    /// one ends too and the server's plain words are shown.
    pub fn exchange_signin_code(a: &mut WebAccount, code: String) {
        let Some(issuer) = a.issuer.clone() else {
            return;
        };
        let events = a.events.clone();
        let old = a.session.clone();
        a.busy = true;
        wasm_bindgen_futures::spawn_local(async move {
            let form = client::signin_code_form(ocw_auth::CLIENT_WEB, &code);
            let r = call("POST", &format!("{issuer}/token"), Some(&form), None).await;
            let e = match r {
                Ok((status, body)) => match client::parse_token_response(status, &body) {
                    Ok(t) => match Session::from_response(
                        &t,
                        now_s(),
                        &issuer,
                        ocw_auth::CLIENT_WEB,
                        None,
                        None,
                    ) {
                        Ok(s) => Event::Session(s),
                        Err(m) => Event::Failed {
                            message: m,
                            sign_out: true,
                        },
                    },
                    Err(client::TokenError::InvalidGrant(m)) => Event::Failed {
                        message: m,
                        sign_out: true,
                    },
                    Err(e) => Event::Failed {
                        message: e.to_string(),
                        sign_out: true,
                    },
                },
                Err(m) => Event::Failed {
                    message: m,
                    sign_out: true,
                },
            };
            match &e {
                Event::Session(s) => {
                    if let Some(gone) = super::superseded(old.as_ref(), s, true) {
                        if gone.account_id != s.account_id {
                            info!("account: the sign-in code's account replaces the kept one");
                        }
                        revoke(gone).await;
                    }
                }
                _ => {
                    if let Some(o) = &old {
                        revoke(o).await;
                    }
                }
            }
            events.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        });
    }

    pub fn refresh(a: &mut WebAccount) {
        let Some(s) = a.session.clone() else {
            return;
        };
        if s.refresh_token.is_none() {
            return;
        }
        let events = a.events.clone();
        a.busy = true;
        wasm_bindgen_futures::spawn_local(async move {
            let e = with_lock(refresh_locked(s)).await;
            events.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        });
    }

    pub fn unlink(a: &mut WebAccount, p: Provider) {
        let Some(s) = a.session.clone() else {
            return;
        };
        let events = a.events.clone();
        a.busy = true;
        wasm_bindgen_futures::spawn_local(async move {
            let url = format!("{}/account/providers/{}", s.issuer, p.id());
            match call("DELETE", &url, None, Some(&s.access_token)).await {
                Ok((200, _)) => {
                    // New tokens name the providers now linked.
                    let e = with_lock(refresh_locked(s)).await;
                    events.lock().unwrap_or_else(|e| e.into_inner()).push(e);
                }
                Ok((_, body)) => {
                    events
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Event::Failed {
                            message: serde_json::from_str::<ocw_auth::oidc::ErrorResponse>(&body)
                                .ok()
                                .and_then(|e| e.error_description)
                                .unwrap_or_else(|| "not unlinked".into()),
                            sign_out: false,
                        })
                }
                Err(m) => events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Event::Failed {
                        message: m,
                        sign_out: false,
                    }),
            }
        });
    }

    pub fn sign_out(a: &mut WebAccount) {
        let s = a.session.take();
        forget();
        a.state = AccountState::SignedOut;
        let events = a.events.clone();
        if let Some(s) = s
            && let Some(rt) = s.refresh_token.clone()
        {
            wasm_bindgen_futures::spawn_local(async move {
                let form = client::revoke_form(&s.client_id, &rt);
                let _ = call("POST", &format!("{}/revoke", s.issuer), Some(&form), None).await;
                events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Event::SignedOut);
            });
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use net::{call_json, call_json_if_match, local_get, local_set, random_key};
use net::{
    exchange, exchange_signin_code, forget, go, keep, keep_tab, open_tab, providers, refresh,
    sign_out, unlink, watch_restore,
};

/// The page start (wasm): the redirect's code, the original query back
/// into the address bar, the kept session.
#[cfg(target_arch = "wasm32")]
pub fn start_page(query: &str, page_default: Option<&str>) -> (String, AccountStart) {
    let saved = net::session_get(PENDING_KEY)
        .and_then(|s| serde_json::from_str::<SavedLogin>(&s).ok())
        .map(|mut l| {
            l.issuer = ocw_client::public::migrate_issuer(&l.issuer);
            l
        });
    let (url, path) = net::page_url();
    let (query, callback) = page_start(query, saved, &path);
    if callback.is_some() {
        net::session_remove(PENDING_KEY);
        net::replace_url(&format!("{url}{query}"));
    }
    let issuer = page_issuer(&query, page_default);
    let stored = net::stored_session().filter(|s| Some(&s.issuer) == issuer.as_ref());
    // The account page's sign-in code (spec 9.2): index.html moved it from
    // `#signin=` into this tab's storage; a page without that script takes
    // it from the fragment and clears the address bar itself. Used once.
    let mut code = net::session_get(SIGNIN_KEY);
    net::session_remove(SIGNIN_KEY);
    if let Some((c, rest)) = net::hash().and_then(|h| client::signin_code_of_fragment(&h)) {
        let rest = if rest.is_empty() {
            String::new()
        } else {
            format!("#{rest}")
        };
        net::replace_url(&format!("{url}{query}{rest}"));
        code.get_or_insert(c);
    }
    let code = code.filter(|c| !c.trim().is_empty() && issuer.is_some());
    if code.is_some() {
        // This tab's access token may be another account's.
        net::session_remove(ACCESS_KEY);
    }
    (
        query,
        AccountStart {
            issuer,
            callback,
            stored,
            code,
        },
    )
}

/// The access token of this tab for a remote ride's hello (wasm).
#[cfg(target_arch = "wasm32")]
pub fn tab_access_token() -> Option<String> {
    net::tab_access_token()
}

#[cfg(test)]
mod tests {
    /// A session or `auth=` saved with the old issuer (port 44433) is the
    /// current issuer now; a different issuer stays different.
    #[test]
    fn an_old_issuer_is_migrated() {
        let mut old = kept("rt1");
        old.issuer = "https://ocw.newk.it:44433/id".into();
        let s = migrate_session(old.clone());
        assert_eq!(s.issuer, ocw_client::public::PUBLIC_ACCOUNT_SERVER);
        assert_eq!(s.refresh_token, old.refresh_token);
        let mut other = kept("rt1");
        other.issuer = "https://other.example:44433/id".into();
        assert_eq!(migrate_session(other.clone()).issuer, other.issuer);
        assert_eq!(
            page_issuer("?auth=https://ocw.newk.it:44433/id", None).as_deref(),
            Some(ocw_client::public::PUBLIC_ACCOUNT_SERVER)
        );
        assert_eq!(
            page_issuer("", Some("https://ocw-test.newk.it:44433/id/")).as_deref(),
            Some("https://ocw-test.newk.it/id")
        );
    }

    use super::*;

    fn saved() -> SavedLogin {
        SavedLogin {
            issuer: "https://accounts.example.org".into(),
            login: PendingLogin::new(
                &[7; 96],
                "https://ride.example.org/",
                Some(Provider::Google),
            ),
            query: "?world=liechtenstein&auth=https%3A%2F%2Faccounts.example.org".into(),
            linking: false,
        }
    }

    #[test]
    fn the_redirect_brings_back_the_original_query() {
        let s = saved();
        let q = format!(
            "?code=c0de&state={}&iss=https%3A%2F%2Faccounts.example.org",
            s.login.state
        );
        let (query, cb) = page_start(&q, Some(s.clone()), "/");
        assert_eq!(query, s.query);
        assert_eq!(cb.unwrap().0, Callback::Code("c0de".into()));
        // Another state (a forged link) or issuer: the page's own query.
        for bad in [
            "?code=c0de&state=forged".to_owned(),
            format!(
                "?code=c0de&state={}&iss=https%3A%2F%2Fevil.example",
                s.login.state
            ),
        ] {
            let (query, cb) = page_start(&bad, Some(s.clone()), "/");
            assert_eq!(query, bad);
            assert!(cb.is_none());
        }
        // No login waiting: the query as it is.
        let (query, cb) = page_start("?world=x", None, "/");
        assert_eq!((query.as_str(), cb.is_none()), ("?world=x", true));
        // A denial comes back too.
        let q = format!("?error=access_denied&state={}", s.login.state);
        let (_, cb) = page_start(&q, Some(s), "/");
        assert!(matches!(cb.unwrap().0, Callback::Denied(_)));
    }

    #[test]
    fn the_accounts_server_option_and_the_stored_session() {
        assert_eq!(
            issuer_from_query("?world=x&auth=https%3A%2F%2Faccounts.example.org%2F").as_deref(),
            Some("https://accounts.example.org")
        );
        assert_eq!(
            issuer_from_query("auth=http://127.0.0.1:8480").as_deref(),
            Some("http://127.0.0.1:8480")
        );
        assert_eq!(
            issuer_from_query("auth=http://evil.example"),
            None,
            "plain http"
        );
        assert_eq!(issuer_from_query("world=x"), None);
        let s = Session {
            issuer: "i".into(),
            client_id: "ocw-web".into(),
            access_token: "secret-access".into(),
            access_expires_at: 99,
            refresh_token: Some("rt".into()),
            account_id: "acc".into(),
            name: "N".into(),
            providers: vec![],
        };
        let kept = stored(&s);
        assert!(kept.access_token.is_empty() && kept.refresh_token.is_some());
    }

    /// The page signs in at its own accounts server (spec 9.2 H3: the
    /// public page names the public one) unless `auth=` replaces it.
    #[test]
    fn the_page_default_and_the_auth_option() {
        use ocw_client::public::PUBLIC_ACCOUNT_SERVER as PUBLIC;
        assert_eq!(
            page_issuer("world=x", Some(PUBLIC)).as_deref(),
            Some(PUBLIC)
        );
        assert_eq!(page_issuer("", None), None);
        // A development backend replaces the default.
        assert_eq!(
            page_issuer("?auth=http%3A%2F%2F127.0.0.1%3A8480%2F", Some(PUBLIC)).as_deref(),
            Some("http://127.0.0.1:8480")
        );
        // auth=off: none; a refused value keeps the page's.
        assert_eq!(page_issuer("auth=off&world=x", Some(PUBLIC)), None);
        assert_eq!(page_issuer("auth=NONE", Some(PUBLIC)), None);
        assert_eq!(
            page_issuer("auth=http://evil.example", Some(PUBLIC)).as_deref(),
            Some(PUBLIC)
        );
    }

    /// One generic *Sign in* whatever the server offers (9.1.1,
    /// 2026-12-01); it goes to the server's `/authorize` with the page as
    /// the redirect and no provider, so the server shows its choice page.
    #[test]
    fn the_page_has_one_generic_sign_in() {
        let mut a = WebAccount {
            issuer: Some("https://accounts.example.org/id".into()),
            ..WebAccount::default()
        };
        for p in [
            None,
            Some(vec![Provider::Google]),
            Some(Provider::EVERY.to_vec()),
        ] {
            a.providers = p;
            assert_eq!(
                ocw_client::account::rows(&a.info(), false)
                    .iter()
                    .map(|r| r.label.as_str())
                    .collect::<Vec<_>>(),
                ["Sign in", "Sign in with a code"]
            );
        }
        let page = "https://newkit.github.io/OCW/";
        let login = PendingLogin::new(&[7; 96], page, None);
        let url = sign_in_url("https://accounts.example.org/id", &login);
        assert!(
            url.starts_with("https://accounts.example.org/id/authorize?"),
            "{url}"
        );
        assert!(!url.contains("provider="), "{url}");
        assert!(url.contains("client_id=ocw-web"), "{url}");
        assert!(
            url.contains("redirect_uri=https%3A%2F%2Fnewkit.github.io%2FOCW%2F"),
            "{url}"
        );
        // A provider by name (`account signin google`) still goes straight
        // there.
        let google = PendingLogin::new(&[7; 96], page, Some(Provider::Google));
        assert!(
            sign_in_url("https://accounts.example.org/id", &google).contains("provider=google")
        );
        assert_eq!(
            a.info().manage_url().as_deref(),
            Some("https://accounts.example.org/id/account")
        );
    }

    #[test]
    fn the_command_and_page_without_a_server() {
        use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<crate::menu::AccountMenu>()
            .add_plugins(WebAccountPlugin);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("account signin google");
        app.update();
        let log = app.world().resource::<ConsoleState>().log().to_vec();
        assert!(log.last().unwrap().contains("not set up"), "{log:?}");
        let menu = app.world().resource::<crate::menu::AccountMenu>();
        assert!(menu.issuer.is_none());
        assert!(menu.status().contains("anonymously"));
    }

    fn kept(rt: &str) -> Session {
        Session {
            issuer: "https://accounts.example.org".into(),
            client_id: "ocw-web".into(),
            access_token: "at".into(),
            access_expires_at: 100,
            refresh_token: Some(rt.into()),
            account_id: "acc-ada".into(),
            name: "Ada Rider".into(),
            providers: vec![],
        }
    }

    #[test]
    fn a_page_out_of_the_bfcache_takes_the_stored_token() {
        let mut a = WebAccount {
            session: Some(kept("rt1")),
            ..WebAccount::default()
        };
        a.state = a.signed_in_state();
        // Another load rotated the token while this page slept.
        apply_restored(&mut a, Some(kept("rt2")));
        assert_eq!(
            a.session.as_ref().unwrap().refresh_token.as_deref(),
            Some("rt2")
        );
        assert!(matches!(a.state, AccountState::SignedIn { .. }));
        // Signed out elsewhere: this page ends its own session.
        apply_restored(&mut a, None);
        assert!(a.session.is_none());
        assert!(matches!(a.state, AccountState::SignedOut));
    }
}
