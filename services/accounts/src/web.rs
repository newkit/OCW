//! The website's sign-in (spec 9.2 H6): **web sessions** for the account
//! page `/account` and the "Continue as …" of `/authorize`.
//!
//! A sign-in started on the website goes through the same `/authorize`
//! as the apps – Google or e-mail and password – with the account page's
//! own first-party client [`ocw_auth::CLIENT_ACCOUNT_WEB`] (its one
//! redirect URI the issuer's `/account/callback`, PKCE, `state` bound to
//! the browser by a short-lived cookie). Its code is redeemed here without
//! tokens: it becomes a server-side session – a random 256-bit id in the
//! cookie `__Host-ocw_session` (`Secure`, `HttpOnly`, `SameSite=Lax`,
//! `Path=/`), only its SHA-256 stored ([`SessionStore`]: PostgreSQL's
//! `web_sessions`, migration `0008`, or memory). A session ends when unused
//! for `tokens.web_idle_s` (a day), at its sign-in plus `tokens.web_max_s`
//! (14 days), on *Sign out*, *Sign out everywhere*, a new password and with
//! the account. Linking Google uses a link ticket bound to the session's
//! account; deleting the account wants a sign-in at most 15 minutes old
//! (the password asked again, or a new sign-in with `prompt=login`).
//!
//! Transport-free like [`AuthService`]; the pages are in
//! [`crate::account_page`], the HTTP side in `routes`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ocw_auth::client::{Callback, PendingLogin};
use ocw_auth::{Provider, token_hash};

use crate::AccountHooks;
use crate::service::AuthService;
use crate::store::{Account, Family};
use crate::templates::Lang;

/// A web session (only the SHA-256 of its cookie value is kept).
#[derive(Clone, PartialEq, Eq)]
pub struct WebSession {
    pub hash: String,
    pub account: String,
    pub created_at: i64,
    pub last_seen: i64,
    /// The sign-in plus `web_max_s`.
    pub expires_at: i64,
    /// The last sign-in (a re-authentication moves it).
    pub auth_time: i64,
    /// The browser's short name ("Firefox on Linux").
    pub label: String,
}

impl std::fmt::Debug for WebSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "WebSession {{ hash: ***, account: {}, label: {:?} }}",
            self.account, self.label
        )
    }
}

/// Where the web sessions are kept.
pub trait SessionStore: Send + Sync {
    fn put_session(&self, s: &WebSession) -> Result<(), String>;
    fn session(&self, hash: &str) -> Result<Option<WebSession>, String>;
    /// Marks the session used at `now`.
    fn touch_session(&self, hash: &str, now: i64) -> Result<(), String>;
    /// A new sign-in in this session (re-authentication).
    fn set_session_auth(&self, hash: &str, auth_time: i64) -> Result<(), String>;
    /// The account's sessions, oldest first.
    fn sessions(&self, account: &str) -> Result<Vec<WebSession>, String>;
    fn end_session(&self, hash: &str) -> Result<(), String>;
    /// Ends every session of the account except `keep`; the number ended.
    fn end_sessions(&self, account: &str, keep: Option<&str>) -> Result<u64, String>;
    /// Forgets the sessions past their end or unused since `idle_before`.
    fn purge_sessions(&self, now: i64, idle_before: i64) -> Result<u64, String>;
}

/// The web sessions in memory (tests, development).
#[derive(Default)]
pub struct MemSessions(Mutex<HashMap<String, WebSession>>);

impl MemSessions {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, WebSession>) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl SessionStore for MemSessions {
    fn put_session(&self, s: &WebSession) -> Result<(), String> {
        self.with(|m| m.insert(s.hash.clone(), s.clone()));
        Ok(())
    }

    fn session(&self, hash: &str) -> Result<Option<WebSession>, String> {
        Ok(self.with(|m| m.get(hash).cloned()))
    }

    fn touch_session(&self, hash: &str, now: i64) -> Result<(), String> {
        self.with(|m| {
            if let Some(s) = m.get_mut(hash) {
                s.last_seen = s.last_seen.max(now);
            }
        });
        Ok(())
    }

    fn set_session_auth(&self, hash: &str, auth_time: i64) -> Result<(), String> {
        self.with(|m| {
            if let Some(s) = m.get_mut(hash) {
                s.auth_time = auth_time;
            }
        });
        Ok(())
    }

    fn sessions(&self, account: &str) -> Result<Vec<WebSession>, String> {
        let mut v: Vec<WebSession> = self.with(|m| {
            m.values()
                .filter(|s| s.account == account)
                .cloned()
                .collect()
        });
        v.sort_by(|a, b| (a.created_at, &a.hash).cmp(&(b.created_at, &b.hash)));
        Ok(v)
    }

    fn end_session(&self, hash: &str) -> Result<(), String> {
        self.with(|m| m.remove(hash));
        Ok(())
    }

    fn end_sessions(&self, account: &str, keep: Option<&str>) -> Result<u64, String> {
        Ok(self.with(|m| {
            let n = m.len();
            m.retain(|h, s| s.account != account || Some(h.as_str()) == keep);
            (n - m.len()) as u64
        }))
    }

    fn purge_sessions(&self, now: i64, idle_before: i64) -> Result<u64, String> {
        Ok(self.with(|m| {
            let n = m.len();
            m.retain(|_, s| s.expires_at > now && s.last_seen >= idle_before);
            (n - m.len()) as u64
        }))
    }
}

/// The web sessions in the account's export (no hash) and deletion.
pub struct SessionHooks {
    pub store: Arc<dyn SessionStore>,
}

impl AccountHooks for SessionHooks {
    fn name(&self) -> &str {
        "web_sessions"
    }

    fn export(&self, account: &str) -> serde_json::Value {
        let v = self.store.sessions(account).unwrap_or_default();
        serde_json::Value::Array(
            v.iter()
                .map(|s| {
                    serde_json::json!({
                        "browser": s.label,
                        "signed_in_at": s.created_at,
                        "last_used_at": s.last_seen,
                        "ends_at": s.expires_at,
                    })
                })
                .collect(),
        )
    }

    fn delete(&self, account: &str) {
        if let Err(e) = self.store.end_sessions(account, None) {
            tracing::warn!(error = %e, "deleting the web sessions");
        }
    }
}

/// The browser's short name from its `User-Agent` ("Firefox on Linux"):
/// all that is kept of it.
pub fn browser_label(ua: Option<&str>) -> String {
    let ua = ua.unwrap_or_default();
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("OPR/") {
        "Opera"
    } else if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("Chromium/") || ua.contains("CriOS/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "A browser"
    };
    let os = if ua.contains("Android") {
        Some("Android")
    } else if ua.contains("iPhone") || ua.contains("iPad") {
        Some("iOS")
    } else if ua.contains("Windows") {
        Some("Windows")
    } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
        Some("macOS")
    } else if ua.contains("CrOS") {
        Some("ChromeOS")
    } else if ua.contains("Linux") {
        Some("Linux")
    } else {
        None
    };
    match os {
        Some(os) => format!("{browser} on {os}"),
        None => browser.to_owned(),
    }
}

/// A row's public id on the account page: never the session's or the
/// family's own value.
pub fn row_id(secret: &str) -> String {
    token_hash(&format!("ocw-row:{secret}"))[..16].to_owned()
}

/// Why the account page's sign-in was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebPurpose {
    /// Signing in to the account page.
    SignIn,
    /// A new sign-in in the session (before deleting the account).
    Reauth,
    /// Adding a provider (Google) to the session's account.
    Link,
}

/// An account page's sign-in in progress (its `state`).
pub(crate) struct WebLogin {
    pub(crate) login: PendingLogin,
    pub(crate) purpose: WebPurpose,
    pub(crate) created: i64,
}

/// How the account page's sign-in ended (`/account/callback`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebCallback {
    /// A new session: this cookie value.
    SignedIn(String),
    /// The session re-authenticated, or a provider linked.
    Done(WebPurpose),
    /// The provider or the sign-in said no (its words).
    Failed(String),
    /// Unknown, used or another browser's sign-in.
    Expired,
}

/// The account page's session row (sessions list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    /// A browser's label, or an app's name.
    pub name: String,
    pub web: bool,
    pub signed_in: i64,
    pub last_used: i64,
    /// This browser.
    pub current: bool,
}

/// Why deleting the account from the page did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteFail {
    /// The last sign-in is older than 15 minutes: sign in again (or give
    /// the password).
    SignInAgain,
    /// The password given is wrong.
    WrongPassword,
    /// The "I understand" tick is missing.
    NotConfirmed,
    Storage,
}

fn random96() -> [u8; 96] {
    let mut r = [0u8; 96];
    r[..32].copy_from_slice(&crate::random_bytes::<32>());
    r[32..64].copy_from_slice(&crate::random_bytes::<32>());
    r[64..].copy_from_slice(&crate::random_bytes::<32>());
    r
}

impl AuthService {
    /// The account page's redirect URI.
    pub fn web_redirect_uri(&self) -> String {
        format!("{}/account/callback", self.issuer())
    }

    /// The session cookie's name: `__Host-` on HTTPS (Secure, Path=/, no
    /// Domain), a plain name on the loopback development issuer.
    pub fn session_cookie_name(&self) -> &'static str {
        if self.issuer().starts_with("https://") {
            "__Host-ocw_session"
        } else {
            "ocw_session"
        }
    }

    /// The cookie that binds a sign-in's `state` to this browser.
    pub fn login_cookie_name(&self) -> &'static str {
        if self.issuer().starts_with("https://") {
            "__Host-ocw_account_login"
        } else {
            "ocw_account_login"
        }
    }

    /// Starts the account page's sign-in: `(state, the /authorize URL)`.
    /// `Link` needs the session's account and a provider (a link ticket
    /// bound to this sign-in's PKCE challenge); `Reauth` asks for a new
    /// sign-in (`prompt=login`: no "Continue as …").
    pub fn web_login(
        &self,
        purpose: WebPurpose,
        provider: Option<Provider>,
        account: Option<&str>,
    ) -> Result<(String, String), String> {
        let mut login = PendingLogin::new(&random96(), &self.web_redirect_uri(), provider);
        if purpose == WebPurpose::Link {
            let account = account.ok_or("not signed in")?;
            if provider.is_none() {
                return Err("no provider".into());
            }
            login.link_ticket = Some(self.web_link_ticket(account, &login.challenge()));
        }
        let mut url = login.authorize_url(
            &format!("{}/authorize", self.issuer()),
            ocw_auth::CLIENT_ACCOUNT_WEB,
        );
        if purpose == WebPurpose::Reauth {
            url.push_str("&prompt=login");
        }
        let state = login.state.clone();
        let now = self.now();
        self.eph().web_logins.insert(
            state.clone(),
            WebLogin {
                login,
                purpose,
                created: now,
            },
        );
        Ok((state, url))
    }

    /// `/account/callback` (blocking): `query` as it came, `bound` the
    /// browser's login cookie, `current` its session, `label` its name.
    pub fn web_callback(
        &self,
        query: &str,
        bound: Option<&str>,
        current: Option<&WebSession>,
        label: &str,
    ) -> WebCallback {
        let state = form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        if state.is_empty() || !bound.is_some_and(|b| ocw_auth::constant_time_eq(b, &state)) {
            return WebCallback::Expired;
        }
        let Some(w) = self.eph().web_logins.remove(&state) else {
            return WebCallback::Expired;
        };
        let path = format!("/account/callback?{query}");
        let code = match ocw_auth::client::parse_callback(
            &path,
            "/account/callback",
            &w.login,
            self.issuer(),
        ) {
            Callback::Code(c) => c,
            Callback::Denied(why) => return WebCallback::Failed(why),
            _ => return WebCallback::Expired,
        };
        let (account, auth_time) =
            match self.redeem_web_code(&code, &self.web_redirect_uri(), &w.login.verifier) {
                Ok(r) => r,
                Err((_, e)) => {
                    return WebCallback::Failed(e.error_description.unwrap_or(e.error));
                }
            };
        match w.purpose {
            WebPurpose::SignIn => {
                if let Some(old) = current {
                    let _ = self.sessions.end_session(&old.hash);
                }
                match self.new_web_session(&account, auth_time, label) {
                    Some(c) => WebCallback::SignedIn(c),
                    None => WebCallback::Failed("The sign-in could not be kept.".into()),
                }
            }
            WebPurpose::Reauth | WebPurpose::Link => {
                let Some(s) = current.filter(|s| s.account == account) else {
                    return WebCallback::Failed(
                        "You signed in with another account. Sign out first.".into(),
                    );
                };
                if w.purpose == WebPurpose::Reauth {
                    let _ = self.sessions.set_session_auth(&s.hash, auth_time);
                    tracing::info!(%account, "account page: signed in again");
                }
                WebCallback::Done(w.purpose)
            }
        }
    }

    /// A new web session of the account: its cookie value.
    pub(crate) fn new_web_session(
        &self,
        account: &str,
        auth_time: i64,
        label: &str,
    ) -> Option<String> {
        let now = self.now();
        let t = &self.config().tokens;
        let _ = self.sessions.purge_sessions(now, now - t.web_idle_s);
        let id = crate::random_token();
        let s = WebSession {
            hash: token_hash(&id),
            account: account.to_owned(),
            created_at: now,
            last_seen: now,
            expires_at: now + t.web_max_s,
            auth_time,
            label: label.chars().take(60).collect(),
        };
        match self.sessions.put_session(&s) {
            Ok(()) => {
                tracing::info!(%account, "account page: signed in");
                Some(id)
            }
            Err(e) => {
                tracing::warn!(error = %e, "storing a web session");
                None
            }
        }
    }

    /// The browser's session from its cookie value: valid (not idle, not
    /// past its end, the account still there) and marked used.
    pub fn web_session(&self, cookie: Option<&str>) -> Option<(WebSession, Account)> {
        let cookie = cookie.filter(|c| !c.is_empty() && c.len() <= 128)?;
        let hash = token_hash(cookie);
        let s = self.sessions.session(&hash).ok().flatten()?;
        let now = self.now();
        let t = &self.config().tokens;
        if now >= s.expires_at || now - s.last_seen > t.web_idle_s {
            let _ = self.sessions.end_session(&hash);
            return None;
        }
        let a = self.store().account(&s.account)?;
        if now - s.last_seen >= 60 {
            let _ = self.sessions.touch_session(&hash, now);
        }
        Some((s, a))
    }

    /// *Sign out* of this browser.
    pub fn web_sign_out(&self, s: &WebSession) {
        let _ = self.sessions.end_session(&s.hash);
        tracing::info!(account = %s.account, "account page: signed out");
    }

    /// *Sign out everywhere*: every app's refresh tokens (their access
    /// tokens end within 10 minutes) and every web session, this one too.
    pub fn sign_out_everywhere(&self, account: &str) {
        let _ = self.store().revoke_account(account);
        let _ = self.sessions.end_sessions(account, None);
        tracing::info!(%account, "signed out everywhere");
    }

    /// The signed-in apps: the account's refresh-token families still
    /// usable (not revoked, not idle, not past their maximum).
    pub fn app_sessions(&self, account: &str) -> Vec<Family> {
        let now = self.now();
        let t = &self.config().tokens;
        self.store()
            .families(account)
            .into_iter()
            .filter(|f| {
                now - f.last_used <= t.refresh_idle_s && now - f.signed_in <= t.refresh_max_s
            })
            .collect()
    }

    /// The sessions list: this browser first, then the other browsers and
    /// the apps.
    pub fn session_rows(&self, current: &WebSession) -> Vec<SessionRow> {
        let now = self.now();
        let t = &self.config().tokens;
        let mut rows: Vec<SessionRow> = self
            .sessions
            .sessions(&current.account)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| now < s.expires_at && now - s.last_seen <= t.web_idle_s)
            .map(|s| SessionRow {
                id: row_id(&s.hash),
                current: s.hash == current.hash,
                name: s.label,
                web: true,
                signed_in: s.created_at,
                last_used: s.last_seen,
            })
            .collect();
        rows.sort_by_key(|r| !r.current);
        for f in self.app_sessions(&current.account) {
            rows.push(SessionRow {
                id: row_id(&f.family),
                name: self
                    .client(&f.client_id)
                    .map_or_else(|| f.client_id.clone(), |c| c.name.clone()),
                web: false,
                current: false,
                signed_in: f.signed_in,
                last_used: f.last_used,
            });
        }
        rows
    }

    /// Ends one row of the sessions list (another browser or an app); `true`
    /// when it was the account's.
    pub fn end_row(&self, account: &str, id: &str) -> bool {
        if let Some(s) = self
            .sessions
            .sessions(account)
            .unwrap_or_default()
            .into_iter()
            .find(|s| row_id(&s.hash) == id)
        {
            let _ = self.sessions.end_session(&s.hash);
            return true;
        }
        if let Some(f) = self
            .store()
            .families(account)
            .into_iter()
            .find(|f| row_id(&f.family) == id)
        {
            let _ = self.store().revoke_family(&f.family);
            return true;
        }
        false
    }

    /// *Rider name* (blocking): 4N's rules, unique among the riders; the
    /// account's rider renamed (made when it has none yet) and the
    /// account's display name. `Err`: the words to show.
    pub fn web_rename(&self, account: &str, name: &str, lang: Lang) -> Result<String, String> {
        let name = ocw_core::name::check(name).map_err(|e| name_words(&e.to_string(), lang))?;
        let key = ocw_core::name::key(&name);
        let now = self.now();
        // Read, rename, save over the revision read (spec 9.2.1 P3): an app
        // saving in between makes it stale – read again, at most 3 times.
        let mut tries = 0;
        loop {
            tries += 1;
            let (doc, base) = match self.rider_store().rider(account) {
                Ok(Some(d)) => {
                    let r = d.revision;
                    (d.named(&name, now), Some(r))
                }
                Ok(None) => (
                    ocw_account_api::rider::RiderDoc {
                        name: name.clone(),
                        rider: serde_json::json!({ "name": name, "weight_kg": 75.0 }),
                        updated_at: now,
                        revision: 0,
                    },
                    None,
                ),
                Err(e) => {
                    tracing::warn!(error = %e, "rider storage");
                    return Err(storage_words(lang));
                }
            };
            match self.rider_store().put_rider(account, &key, &doc, base) {
                Ok(_) => break,
                Err(crate::riders::PutFail::Stale(_)) if tries < 3 => continue,
                Err(crate::riders::PutFail::NameTaken) => {
                    return Err(taken_words(&name, lang));
                }
                Err(crate::riders::PutFail::Stale(_)) | Err(crate::riders::PutFail::Io(_)) => {
                    tracing::warn!("rider storage: not saved");
                    return Err(storage_words(lang));
                }
            }
        }
        if let Err(e) = self.store().rename(account, &name) {
            tracing::warn!(error = %e, "rider name on the account");
        }
        Ok(name)
    }

    /// *Delete the account* from the page (blocking): wants a sign-in at
    /// most `recent_auth_s` old – this session's, or the password given
    /// now – and the tick.
    pub fn web_delete(
        &self,
        s: &WebSession,
        confirmed: bool,
        password: Option<&str>,
    ) -> Result<(), DeleteFail> {
        if !confirmed {
            return Err(DeleteFail::NotConfirmed);
        }
        let recent = self.now() - s.auth_time <= self.config().tokens.recent_auth_s;
        if !recent {
            match password.filter(|p| !p.is_empty()) {
                Some(pw) => {
                    if !self.account_password_ok(&s.account, pw) {
                        return Err(DeleteFail::WrongPassword);
                    }
                }
                None => return Err(DeleteFail::SignInAgain),
            }
        }
        self.delete_account_now(&s.account)
            .map_err(|_| DeleteFail::Storage)
    }

    /// The account's hearts balance (read-only on the page).
    pub fn hearts(&self, account: &str) -> Option<i64> {
        self.workshop_store().ledger_sum(account).ok()
    }

    /// The language of the account's mails.
    pub fn mail_lang(&self, account: &str) -> Option<Lang> {
        self.email
            .locale(account)
            .ok()
            .flatten()
            .map(|l| Lang::parse(&l))
    }

    pub fn set_mail_lang(&self, account: &str, lang: Lang) {
        if let Err(e) = self.email.set_locale(account, lang.id()) {
            tracing::warn!(error = %e, "the mail language");
        }
    }

    /// *Save changes* on the Profile page (blocking; spec 9.2 H6, the
    /// user's request of 2026-12-01: one button saving all changes): every
    /// field is checked first – nothing is written while any is wrong –
    /// then what changed is written, the name first (the only write that
    /// can still be refused: taken meanwhile) and the language after it; if
    /// the language cannot be written, the name goes back. `Ok`: the
    /// fields that changed (`name`, `lang`; empty: nothing to save).
    /// `Err`: each wrong field with the words to show.
    pub fn web_save_profile(
        &self,
        account: &str,
        current_name: &str,
        form: ProfileForm<'_>,
        page: Lang,
    ) -> Result<Vec<&'static str>, Vec<(&'static str, String)>> {
        let mut errors = Vec::new();
        // The rider name: 4N's rules, unique among the riders.
        let name = match form.name.map(ocw_core::name::check) {
            None => None,
            Some(Ok(n)) => Some(n),
            Some(Err(e)) => {
                errors.push(("name", name_words(&e.to_string(), page)));
                None
            }
        };
        let name = name.filter(|n| n != current_name);
        if let Some(n) = &name {
            match self.rider_store().name_holder(&ocw_core::name::key(n)) {
                Ok(Some(holder)) if holder != account => {
                    errors.push(("name", taken_words(n, page)));
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "rider storage");
                    errors.push(("form", storage_words(page)));
                }
            }
        }
        // The mails' language: English or German.
        let shown = self.mail_lang(account).unwrap_or(page);
        let lang = match form.lang {
            None => None,
            Some("en") => Some(Lang::En),
            Some("de") => Some(Lang::De),
            Some(_) => {
                errors.push((
                    "lang",
                    match page {
                        Lang::En => "Choose English or Deutsch.".into(),
                        Lang::De => "Wähle English oder Deutsch.".into(),
                    },
                ));
                None
            }
        };
        let lang = lang.filter(|l| *l != shown);
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut changed = Vec::new();
        if let Some(n) = &name {
            self.web_rename(account, n, page)
                .map_err(|e| vec![("name", e)])?;
            changed.push("name");
        }
        if let Some(l) = lang {
            if let Err(e) = self.email.set_locale(account, l.id()) {
                tracing::warn!(error = %e, "the mail language");
                if name.is_some() {
                    // All or nothing: the name goes back.
                    let _ = self.web_rename(account, current_name, page);
                }
                return Err(vec![("form", storage_words(page))]);
            }
            changed.push("lang");
        }
        if let Some((public, helmet)) = form.portrait {
            match self.portraits().set_settings(self, account, public, helmet) {
                Ok(true) => changed.push("portrait"),
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "the picture's settings");
                    return Err(vec![("form", storage_words(page))]);
                }
            }
        }
        Ok(changed)
    }
}

/// The Profile form's fields as sent (`None`: not in the form).
#[derive(Debug, Clone, Copy, Default)]
pub struct ProfileForm<'a> {
    pub name: Option<&'a str>,
    pub lang: Option<&'a str>,
    /// The picture's settings (spec 9.2.1): (*Show my picture* on the
    /// public pages, the helmet on).
    pub portrait: Option<(bool, bool)>,
}

/// A refused rider name in the page's language.
fn name_words(e: &str, lang: Lang) -> String {
    let mut c = e.chars();
    match lang {
        Lang::De => format!("Dieser Name geht nicht: {e}."),
        Lang::En => format!(
            "{}{}.",
            c.next()
                .map(|f| f.to_uppercase().collect::<String>())
                .unwrap_or_default(),
            c.as_str()
        ),
    }
}

fn taken_words(name: &str, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{name} is taken by another rider: choose another name."),
        Lang::De => format!("{name} hat schon ein anderer Fahrer: Wähle einen anderen Namen."),
    }
}

fn storage_words(lang: Lang) -> String {
    match lang {
        Lang::En => "Something went wrong. Try again later.".into(),
        Lang::De => "Etwas ist schiefgegangen. Versuche es später noch einmal.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_labels_name_only_the_browser_and_system() {
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        let chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let edge = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
        let safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1";
        let android = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
        assert_eq!(browser_label(Some(firefox)), "Firefox on Linux");
        assert_eq!(browser_label(Some(chrome)), "Chrome on Windows");
        assert_eq!(browser_label(Some(edge)), "Edge on Windows");
        assert_eq!(browser_label(Some(safari)), "Safari on iOS");
        assert_eq!(browser_label(Some(android)), "Chrome on Android");
        assert_eq!(browser_label(None), "A browser");
        assert_eq!(browser_label(Some("curl/8.0")), "A browser");
    }

    #[test]
    fn the_memory_store_ends_and_purges_sessions() {
        let m = MemSessions::default();
        let s = |h: &str, a: &str, last: i64, end: i64| WebSession {
            hash: h.into(),
            account: a.into(),
            created_at: 0,
            last_seen: last,
            expires_at: end,
            auth_time: 0,
            label: "Firefox on Linux".into(),
        };
        m.put_session(&s("h1", "a", 10, 100)).unwrap();
        m.put_session(&s("h2", "a", 10, 100)).unwrap();
        m.put_session(&s("h3", "b", 10, 100)).unwrap();
        assert!(!format!("{:?}", s("secret", "a", 0, 0)).contains("secret"));
        assert_eq!(m.end_sessions("a", Some("h1")).unwrap(), 1);
        assert_eq!(m.sessions("a").unwrap().len(), 1);
        m.touch_session("h1", 50).unwrap();
        m.set_session_auth("h1", 49).unwrap();
        let h1 = m.session("h1").unwrap().unwrap();
        assert_eq!((h1.last_seen, h1.auth_time), (50, 49));
        // h3 idle since 10, h1 seen at 50: an idle limit of 20 keeps h1.
        assert_eq!(m.purge_sessions(60, 20).unwrap(), 1);
        assert!(m.session("h3").unwrap().is_none());
        assert_eq!(m.purge_sessions(100, 0).unwrap(), 1, "past its end");
        let hooks = SessionHooks {
            store: Arc::new(MemSessions::default()),
        };
        hooks.store.put_session(&s("h9", "c", 1, 100)).unwrap();
        let e = hooks.export("c");
        assert_eq!(e[0]["browser"], "Firefox on Linux");
        assert!(!e.to_string().contains("h9"), "no hash in the export");
        hooks.delete("c");
        assert!(hooks.store.sessions("c").unwrap().is_empty());
    }

    #[test]
    fn row_ids_are_not_the_secrets() {
        let id = row_id("family-or-hash");
        assert_eq!(id.len(), 16);
        assert!(!id.contains("family"));
        assert_eq!(id, row_id("family-or-hash"));
        assert_ne!(id, row_id("another"));
    }
}
