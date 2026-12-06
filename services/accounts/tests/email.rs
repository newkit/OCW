//! E-mail accounts and the outgoing mail end to end (spec 9.2 H4 / H5),
//! over HTTP on the loopback interface: the backend, the fake Google and a
//! fake SMTP server in-process, [`TestBrowser`] as the user. No network
//! beyond 127.0.0.1. Made-up names only.
//!
//! Sign-up → mail → confirm → signed in → the app's code → tokens; an
//! unconfirmed address cannot sign in and is forgotten after 48 hours; the
//! same answer for unknown addresses and wrong passwords; the delay after
//! failures; a reset revokes every session; links single use and
//! expiring; the honeypot, the form time and the limits; a Google sign-in
//! with the address of an e-mail account is not merged; a password added
//! to a Google account; the device page; export and deletion; the mailer's
//! retries – on memory, and on PostgreSQL with `OCW_TEST_DATABASE_URL`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use ocw_accounts::AuthService;
use ocw_accounts::config::{Config, PasswordConfig};
use ocw_accounts::email::SIGN_IN_FAILED;
use ocw_accounts::fake::{FakeGoogle, FakeSmtp, Page, TestBrowser};
use ocw_auth::client::{self, Callback, PendingLogin, Session};
use ocw_auth::oidc::{DeviceAuthorization, Discovery, LinkTicket, TokenResponse, UserInfo};
use ocw_auth::{CLIENT_DESKTOP, CLIENT_KIOSK, Provider};

const APP: &str = "http://127.0.0.1:5999/callback";
const PW: &str = "violet tandem lighthouse";

struct Env {
    _rt: tokio::runtime::Runtime,
    svc: Arc<AuthService>,
    issuer: String,
    google: FakeGoogle,
    smtp: FakeSmtp,
    clock: Arc<AtomicI64>,
    browser: TestBrowser,
}

fn real_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[cfg(feature = "postgres")]
fn postgres() -> Option<Arc<ocw_accounts::pg::PgStore>> {
    match std::env::var("OCW_TEST_DATABASE_URL") {
        Ok(u) if !u.is_empty() => {
            Some(Arc::new(ocw_accounts::pg::PgStore::connect(&u, 4).unwrap()))
        }
        _ => {
            assert!(
                std::env::var("OCW_REQUIRE_POSTGRES").as_deref() != Ok("1"),
                "OCW_REQUIRE_POSTGRES=1 but no OCW_TEST_DATABASE_URL"
            );
            eprintln!("skipped: no OCW_TEST_DATABASE_URL (make test-accounts)");
            None
        }
    }
}

fn env_with(pg: bool, tune: impl FnOnce(&mut Config)) -> Option<Env> {
    #[cfg(feature = "postgres")]
    let store = if pg { Some(postgres()?) } else { None };
    #[cfg(not(feature = "postgres"))]
    if pg {
        return None;
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let clock = Arc::new(AtomicI64::new(real_now() / 86_400 * 86_400 + 3600));
    let c = clock.clone();
    let (svc, issuer, google, smtp) = rt.block_on(async move {
        let google = FakeGoogle::start().await.unwrap();
        let smtp = FakeSmtp::start().await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let mut cfg = Config::dev(&issuer);
        cfg.google = Some(google.config());
        cfg.mail = Some(smtp.config());
        // Quick hashing for the tests; the defaults are checked in
        // `password`'s unit tests.
        cfg.password = PasswordConfig {
            memory_kib: 256,
            iterations: 1,
            parallelism: 1,
            max_parallel: 4,
        };
        cfg.rate_limit.per_minute = 1000;
        cfg.rate_limit.signup_per_hour = 1000;
        cfg.rate_limit.signin_per_minute = 1000;
        cfg.rate_limit.reset_per_hour = 1000;
        tune(&mut cfg);
        let mut svc =
            AuthService::with_clock(cfg, Arc::new(move || c.load(Ordering::SeqCst))).unwrap();
        #[cfg(feature = "postgres")]
        if let Some(pg) = store {
            svc = svc
                .with_store(pg.clone())
                .with_email_store(pg.clone())
                .with_rider_store(pg);
        }
        let svc = Arc::new(svc);
        let s = svc.clone();
        tokio::spawn(async move { ocw_accounts::serve(s, listener).await });
        (svc, issuer, google, smtp)
    });
    Some(Env {
        _rt: rt,
        svc,
        issuer,
        google,
        smtp,
        clock,
        browser: TestBrowser::new(),
    })
}

fn env() -> Env {
    env_with(false, |_| {}).unwrap()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

fn post(url: &str, body: &str, bearer: Option<&str>) -> (u16, String) {
    let mut req = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some(t) = bearer {
        req = req.header("authorization", &format!("Bearer {t}"));
    }
    let mut r = req.send(body).unwrap();
    (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
}

fn get(url: &str, bearer: Option<&str>) -> (u16, String) {
    let mut req = agent().get(url);
    if let Some(t) = bearer {
        req = req.header("authorization", &format!("Bearer {t}"));
    }
    let mut r = req.call().unwrap();
    (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
}

/// A unique made-up address per test run (the PostgreSQL database is
/// shared by the tests).
fn addr(name: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}.{}.{t}@example.org", std::process::id())
}

/// A unique made-up rider name (2 – 20 characters).
fn rider(name: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name} {}", t % 100_000_000)
}

fn field(body: &str, name: &str) -> String {
    TestBrowser::field(body, name).unwrap_or_else(|| panic!("no {name} in {body}"))
}

impl Env {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }

    fn advance(&self, s: i64) {
        self.clock.fetch_add(s, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        self.clock.load(Ordering::SeqCst)
    }

    fn pending(&self, provider: Option<Provider>) -> PendingLogin {
        let mut r = [0u8; 96];
        getrandom::fill(&mut r).unwrap();
        PendingLogin::new(&r, APP, provider)
    }

    fn authorize(&self, p: &PendingLogin, client_id: &str) -> Page {
        let url = p.authorize_url(&self.url("/authorize"), client_id);
        self.browser.open(&url).unwrap()
    }

    /// Fills and sends a form shown on `page` (its hidden fields kept),
    /// a few seconds after it was shown (the form time).
    fn send(&self, page: &Page, action: &str, extra: &[(&str, &str)]) -> Page {
        self.advance(3);
        let mut pairs: Vec<(String, String)> = ["csrf", "t", "req", "token", "user_code"]
            .iter()
            .filter_map(|k| TestBrowser::field(&page.body, k).map(|v| (k.to_string(), v)))
            .collect();
        for (k, v) in extra {
            pairs.retain(|(n, _)| n != k);
            pairs.push((k.to_string(), v.to_string()));
        }
        let p: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.browser.submit(&self.url(action), &p).unwrap()
    }

    fn send_until(
        &self,
        page: &Page,
        action: &str,
        extra: &[(&str, &str)],
    ) -> Result<String, Page> {
        self.advance(3);
        let mut pairs: Vec<(String, String)> = ["csrf", "t", "req", "token", "user_code"]
            .iter()
            .filter_map(|k| TestBrowser::field(&page.body, k).map(|v| (k.to_string(), v)))
            .collect();
        for (k, v) in extra {
            pairs.push((k.to_string(), v.to_string()));
        }
        let p: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.browser.submit_until(&self.url(action), &p, APP)
    }

    /// The sign-up form, sent.
    fn signup(&self, req: Option<&str>, email: &str, pw: &str, name: &str) -> Page {
        let url = match req {
            Some(r) => format!("{}?{}", self.url("/signup"), client::form(&[("req", r)])),
            None => self.url("/signup"),
        };
        let form = self.browser.open(&url).unwrap();
        assert_eq!(form.status, 200, "{}", form.body);
        self.send(
            &form,
            "/signup",
            &[
                ("email", email),
                ("password", pw),
                ("name", name),
                ("age", "yes"),
            ],
        )
    }

    /// The mails to `to` so far (the outbox delivered first).
    fn mails(&self, to: &str) -> Vec<ocw_accounts::fake::Received> {
        self.svc.deliver_mail();
        self.smtp.to(to)
    }

    fn last_link(&self, to: &str, path: &str) -> String {
        let m = self.mails(to);
        let last = m.last().unwrap_or_else(|| panic!("no mail to {to}"));
        last.link(&self.url(path))
            .unwrap_or_else(|| panic!("no {path} link in {}", last.text()))
    }

    /// Opens a mailed confirmation link and presses its button.
    fn confirm(&self, link: &str) -> Page {
        let page = self.browser.open(link).unwrap();
        assert_eq!(page.status, 200, "{}", page.body);
        assert!(page.body.contains("Confirm my address"), "{}", page.body);
        self.send(&page, "/confirm", &[])
    }

    /// A confirmed e-mail account without an app (the home page's way).
    fn account(&self, email: &str, name: &str) {
        let p = self.signup(None, email, PW, name);
        assert!(p.body.contains("Check your mail"), "{}", p.body);
        let link = self.last_link(email, "/confirm?token=");
        let done = self.confirm(&link);
        assert!(done.body.contains("Your account is ready"), "{}", done.body);
    }

    fn code_of(&self, p: &PendingLogin, redirect: &str) -> String {
        let target = redirect.strip_prefix("http://127.0.0.1:5999").unwrap();
        match client::parse_callback(target, client::LOOPBACK_PATH, p, &self.issuer) {
            Callback::Code(c) => c,
            other => panic!("{other:?}: {redirect}"),
        }
    }

    fn session(&self, p: &PendingLogin, redirect: &str) -> Session {
        let code = self.code_of(p, redirect);
        let (s, b) = post(
            &self.url("/token"),
            &p.code_form(CLIENT_DESKTOP, &code),
            None,
        );
        let t: TokenResponse = client::parse_token_response(s, &b).unwrap();
        Session::from_response(
            &t,
            self.now(),
            &self.issuer,
            CLIENT_DESKTOP,
            Some(&p.nonce),
            None,
        )
        .unwrap()
    }

    /// Signs in with the e-mail form (`provider=password`): the app's
    /// redirect, or the page it ended on.
    fn password_sign_in(&self, email: &str, pw: &str) -> (PendingLogin, Result<String, Page>) {
        let p = self.pending(Some(Provider::Password));
        let page = self.authorize(&p, CLIENT_DESKTOP);
        assert_eq!(page.status, 200, "{}", page.body);
        let r = self.send_until(&page, "/login", &[("email", email), ("password", pw)]);
        (p, r)
    }

    fn sign_in(&self, email: &str, pw: &str) -> Session {
        let (p, r) = self.password_sign_in(email, pw);
        let redirect = r.unwrap_or_else(|page| panic!("not signed in: {}", page.body));
        self.session(&p, &redirect)
    }

    fn userinfo(&self, s: &Session) -> UserInfo {
        let (st, b) = get(&self.url("/userinfo"), Some(&s.access_token));
        assert_eq!(st, 200, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    fn has_account(&self, email: &str) -> bool {
        self.svc
            .store()
            .find_identity(Provider::Password, &email.to_lowercase())
            .is_some()
    }
}

/// The whole way: an app's sign-in → *Create an account* → the form →
/// "check your mail" (no account yet) → the mail → the link → back in the
/// app with a code → tokens for the new account with its rider.
fn sign_up_from_an_app(e: &Env) {
    let p = e.pending(None);
    let choice = e.authorize(&p, CLIENT_DESKTOP);
    assert_eq!(choice.status, 200);
    assert!(
        choice.body.contains("Forgot your password?"),
        "{}",
        choice.body
    );
    assert!(choice.body.contains("No account? Create one"));
    let req = field(&choice.body, "req");
    let email = addr("Ada.Rider");
    let name = rider("Ada");
    let sent = e.signup(Some(&req), &email, PW, &name);
    assert_eq!(sent.status, 200, "{}", sent.body);
    assert!(sent.body.contains("We sent a link to"), "{}", sent.body);
    assert!(
        !e.has_account(&email),
        "no account before the link is opened"
    );
    let mails = e.mails(&email);
    assert_eq!(mails.len(), 1);
    let m = &mails[0];
    assert_eq!(m.subject(), "Confirm your Open Cycling World account");
    assert_eq!(m.from, "noreply@example.org");
    assert!(m.text().contains("24 hours"));
    assert!(m.html().contains("Confirm my address"));
    let link = m.link(&e.url("/confirm?token=")).unwrap();
    // Opening the link alone uses nothing (mail scanners follow links).
    for _ in 0..2 {
        let page = e.browser.open(&link).unwrap();
        assert!(page.body.contains("Confirm my address"));
    }
    assert!(!e.has_account(&email));
    let page = e.browser.open(&link).unwrap();
    let redirect = e
        .send_until(&page, "/confirm", &[])
        .unwrap_or_else(|p| panic!("{}", p.body));
    let s = e.session(&p, &redirect);
    let u = e.userinfo(&s);
    assert_eq!(u.name, name);
    assert_eq!(u.email.as_deref(), Some(email.as_str()));
    assert_eq!(u.providers.len(), 1);
    assert_eq!(u.providers[0].provider, Provider::Password);
    assert!(e.has_account(&email));
    let r = e.svc.rider_store().rider(&u.sub).unwrap().unwrap();
    assert_eq!(r.name, name);
    // The link works once.
    let again = e.browser.open(&link).unwrap();
    assert!(
        again.body.contains("This link has expired"),
        "{}",
        again.body
    );
    // And the address signs in with its password.
    let s2 = e.sign_in(&email.to_uppercase(), PW);
    assert_eq!(e.userinfo(&s2).sub, u.sub);
}

#[test]
fn sign_up_confirm_and_sign_in_through_an_app() {
    sign_up_from_an_app(&env());
}

#[test]
fn the_flow_on_postgres() {
    if let Some(e) = env_with(true, |_| {}) {
        sign_up_from_an_app(&e);
        // The reset on PostgreSQL too: single-use tokens, the new hash.
        let email = addr("Bea.Climber");
        e.account(&email, &rider("Bea"));
        let s = e.sign_in(&email, PW);
        let page = e.browser.open(&e.url("/reset")).unwrap();
        e.send(&page, "/reset", &[("email", &email)]);
        let link = e.last_link(&email, "/reset/new?token=");
        let form = e.browser.open(&link).unwrap();
        let done = e.send(&form, "/reset/new", &[("password", "copper saddle meadow")]);
        assert!(
            done.body.contains("Your password is changed"),
            "{}",
            done.body
        );
        let rt = s.refresh_token.as_deref().unwrap();
        let (st, _) = post(
            &e.url("/token"),
            &client::refresh_form(CLIENT_DESKTOP, rt),
            None,
        );
        assert_eq!(st, 400, "revoked");
        e.sign_in(&email, "copper saddle meadow");
    }
}

#[test]
fn discovery_names_the_email_sign_in() {
    let e = env();
    let (_, b) = get(&e.url("/.well-known/openid-configuration"), None);
    let d: Discovery = serde_json::from_str(&b).unwrap();
    assert_eq!(d.ocw_providers, [Provider::Google, Provider::Password]);
}

/// What a sign-in page must offer while the server has the e-mail
/// accounts: the address and password form, *Forgot your password?*,
/// *No account? Create one* – and Google beside them, not instead.
fn offers_email_and_google(where_: &str, body: &str) {
    for (what, needle) in [
        ("the e-mail field", r#"name="email""#),
        ("the password field", r#"type="password""#),
        ("the password reset", "/reset"),
        ("the sign-up", "No account? Create one"),
        ("Google", "Sign in with Google"),
    ] {
        assert!(body.contains(needle), "{where_}: no {what}:\n{body}");
    }
}

/// The report of 2026-12-05 ("in 0.2.9 i only saw login via google"):
/// with the public server's providers (Google and e-mail), every way a
/// rider reaches the sign-in offers the e-mail sign-in and the sign-up
/// next to Google – the account page signed out, the desktop's generic
/// *Sign in* (the choice page without `provider`), the browser app's, a
/// second sign-in while a web session is open ("Continue as …"), a
/// `prompt=login` and the kiosk's code page – and the *Create an account*
/// page offers *Use e-mail*. Without a mailer, discovery names no e-mail
/// sign-in and no page shows the form (the two never disagree).
#[test]
fn every_sign_in_page_offers_email_beside_google() {
    const WEB: &str = "http://127.0.0.1:5998/";
    let e = env_with(false, |cfg| {
        let mut clients = Config::default_clients();
        if let Some(c) = clients.iter_mut().find(|c| c.id == ocw_auth::CLIENT_WEB) {
            c.redirect_uris.push(WEB.into());
        }
        cfg.clients = clients;
    })
    .unwrap();
    // The account page, signed out: the choice page of its own client.
    let page = e.browser.open(&e.url("/account")).unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    offers_email_and_google("the account page", &page.body);
    // The desktop's generic sign-in and the browser app's: no provider.
    let p = e.pending(None);
    let desktop = e.authorize(&p, CLIENT_DESKTOP);
    offers_email_and_google("the desktop's sign-in", &desktop.body);
    let web = e
        .browser
        .open(
            &PendingLogin::new(&[7u8; 96], WEB, None)
                .authorize_url(&e.url("/authorize"), ocw_auth::CLIENT_WEB),
        )
        .unwrap();
    assert_eq!(web.status, 200, "{}", web.body);
    offers_email_and_google("the browser app's sign-in", &web.body);
    // *Create an account* from there: e-mail first, Google second.
    let req = field(&desktop.body, "req");
    let create = e
        .browser
        .open(&format!(
            "{}?{}",
            e.url("/create"),
            client::form(&[("req", &req)])
        ))
        .unwrap();
    assert!(create.body.contains("Use e-mail"), "{}", create.body);
    assert!(create.body.contains("Use Google"), "{}", create.body);
    // Signed in on the web (an e-mail account): the next app's sign-in
    // shows "Continue as …" and still the form; `prompt=login` the form.
    let email = addr("Bea.Climber");
    e.account(&email, &rider("Bea"));
    let again = e.authorize(&e.pending(None), CLIENT_DESKTOP);
    assert!(again.body.contains("Continue as"), "{}", again.body);
    offers_email_and_google("a second sign-in (Continue as)", &again.body);
    let fresh = e
        .browser
        .open(&format!(
            "{}&prompt=login",
            e.pending(None)
                .authorize_url(&e.url("/authorize"), CLIENT_DESKTOP)
        ))
        .unwrap();
    assert!(!fresh.body.contains("Continue as"), "{}", fresh.body);
    offers_email_and_google("prompt=login", &fresh.body);
    // The kiosk's code page.
    let (st, b) = post(
        &e.url("/device_authorization"),
        &client::device_start_form(CLIENT_KIOSK),
        None,
    );
    assert_eq!(st, 200, "{b}");
    let d: DeviceAuthorization = serde_json::from_str(&b).unwrap();
    let device = e
        .browser
        .open(d.verification_uri_complete.as_deref().unwrap())
        .unwrap();
    assert!(device.body.contains("/device/password"), "{}", device.body);
    offers_email_and_google("the kiosk's code page", &device.body);

    // No mailer: discovery and the page agree – Google only.
    let off = env_with(false, |cfg| cfg.mail = None).unwrap();
    let (_, b) = get(&off.url("/.well-known/openid-configuration"), None);
    let d: Discovery = serde_json::from_str(&b).unwrap();
    assert_eq!(d.ocw_providers, [Provider::Google]);
    let page = off.authorize(&off.pending(None), CLIENT_DESKTOP);
    assert!(!page.body.contains(r#"type="password""#), "{}", page.body);
    assert!(page.body.contains("Sign in with Google"), "{}", page.body);
}

/// A wrong password and an unknown address: the same status and words;
/// the delay after failures (1 s, doubling) holds even the right password
/// back, and a good sign-in resets it.
#[test]
fn the_same_answer_for_unknown_addresses_and_wrong_passwords() {
    let e = env();
    let email = addr("Cy.Cadence");
    e.account(&email, &rider("Cy"));
    let (_, wrong) = e.password_sign_in(&email, "not the password at all");
    let nobody = addr("Nobody.Here");
    let (_, unknown) = e.password_sign_in(&nobody, PW);
    let (wrong, unknown) = (wrong.unwrap_err(), unknown.unwrap_err());
    assert_eq!(wrong.status, 401);
    assert_eq!(unknown.status, 401);
    for p in [&wrong, &unknown] {
        assert!(
            p.body
                .contains(&ocw_accounts::pages::escape(SIGN_IN_FAILED)),
            "{}",
            p.body
        );
    }
    // The pages differ only in the fresh form fields and the address typed.
    let strip = |b: &str, typed: &str| {
        b.lines()
            .filter(|l| {
                !l.contains("name=\"csrf\"")
                    && !l.contains("name=\"t\"")
                    && !l.contains("name=\"req\"")
                    && !l.contains("href=")
                    && !l.contains("type=\"email\"")
            })
            .collect::<Vec<_>>()
            .join("\n")
            .replace(typed, "")
    };
    assert_eq!(strip(&wrong.body, &email), strip(&unknown.body, &nobody));

    // Failures in a row: the right password waits out the delay.
    let rec = e
        .svc
        .email_store()
        .password(
            &e.svc
                .store()
                .find_identity(Provider::Password, &email.to_lowercase())
                .unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(rec.failed, 1);
    let (_, r) = e.password_sign_in(&email, "still not it, sorry");
    assert!(r.is_err());
    // `send` waits 3 s per form: after 2 failures the delay is 2 s, so a
    // third wrong one in a row makes it 4 s – then the right one is held.
    let (_, r) = e.password_sign_in(&email, "and again a wrong one");
    assert!(r.is_err());
    let (_, held) = e.password_sign_in(&email, PW);
    assert!(
        held.unwrap_err().body.contains("wait a little"),
        "held back in the delay"
    );
    e.advance(30);
    let s = e.sign_in(&email, PW);
    assert!(!s.access_token.is_empty());
    let id = e
        .svc
        .store()
        .find_identity(Provider::Password, &email.to_lowercase())
        .unwrap();
    assert_eq!(
        e.svc.email_store().password(&id).unwrap().unwrap().failed,
        0
    );
}

#[test]
fn an_unconfirmed_address_cannot_sign_in_and_is_forgotten_after_48_hours() {
    let e = env();
    let email = addr("Dee.Descent");
    e.signup(None, &email, PW, &rider("Dee"));
    let link = e.last_link(&email, "/confirm?token=");
    let (_, r) = e.password_sign_in(&email, PW);
    assert!(r.unwrap_err().body.contains("wait a little"));
    // After 24 hours the link has expired; after 48 the sign-up is gone.
    e.advance(24 * 3600 + 1);
    assert!(
        e.browser
            .open(&link)
            .unwrap()
            .body
            .contains("This link has expired")
    );
    e.advance(24 * 3600);
    e.svc.forget_old_links();
    assert!(
        e.browser
            .open(&link)
            .unwrap()
            .body
            .contains("This link has expired")
    );
    assert!(!e.has_account(&email));
}

/// The reset: the same page for every address, a mail only to the real
/// one; the link single use and an hour long; a leaked password refused;
/// the new password ends every session and a notice goes out.
#[test]
fn a_reset_revokes_every_session() {
    let e = env();
    let email = addr("Eli.Echelon");
    e.account(&email, &rider("Eli"));
    let s = e.sign_in(&email, PW);
    let before = e.mails(&email).len();
    let nobody = addr("No.Account");
    for to in [&email, &nobody] {
        let page = e.browser.open(&e.url("/reset")).unwrap();
        let sent = e.send(&page, "/reset", &[("email", to)]);
        assert_eq!(sent.status, 200);
        assert!(
            sent.body.contains("If an account uses this address"),
            "{}",
            sent.body
        );
    }
    assert!(
        e.mails(&nobody).is_empty(),
        "no mail to an address without an account"
    );
    assert_eq!(e.mails(&email).len(), before + 1);
    let m = e.mails(&email).pop().unwrap();
    assert_eq!(m.subject(), "Set a new password for Open Cycling World");
    let link = e.last_link(&email, "/reset/new?token=");
    let form = e.browser.open(&link).unwrap();
    assert!(form.body.contains("Set a new password"));
    // A leaked password is refused, the link stays.
    let weak = e.send(&form, "/reset/new", &[("password", "Password1234")]);
    assert_eq!(weak.status, 422);
    assert!(weak.body.contains("leaked"), "{}", weak.body);
    let form = e.browser.open(&link).unwrap();
    let done = e.send(&form, "/reset/new", &[("password", "copper saddle meadow")]);
    assert!(
        done.body.contains("Your password is changed"),
        "{}",
        done.body
    );
    // Every refresh token of the account is revoked.
    let rt = s.refresh_token.as_deref().unwrap();
    let (st, b) = post(
        &e.url("/token"),
        &client::refresh_form(CLIENT_DESKTOP, rt),
        None,
    );
    assert_eq!(st, 400, "{b}");
    // The old password no longer works, the new one does.
    assert!(e.password_sign_in(&email, PW).1.is_err());
    e.advance(5);
    e.sign_in(&email, "copper saddle meadow");
    // The notice.
    let notice = e.mails(&email).pop().unwrap();
    assert_eq!(notice.subject(), "Your Open Cycling World sign-in changed");
    // Used once.
    assert!(
        e.browser
            .open(&link)
            .unwrap()
            .body
            .contains("This link has expired")
    );
    // A reset link lives an hour.
    let page = e.browser.open(&e.url("/reset")).unwrap();
    e.send(&page, "/reset", &[("email", &email)]);
    let link = e.last_link(&email, "/reset/new?token=");
    e.advance(3601);
    assert!(
        e.browser
            .open(&link)
            .unwrap()
            .body
            .contains("This link has expired")
    );
}

/// A sign-up with an address that has an account: the same page, no
/// second account; the owner gets a mail with a reset link instead. In
/// German, as the browser asked.
#[test]
fn a_sign_up_with_a_known_address_answers_the_same() {
    let e = env();
    let email = addr("Fay.Fondo");
    e.account(&email, &rider("Fay"));
    let sent = e.signup(None, &email, "another fine password", &rider("Fay Two"));
    assert!(sent.body.contains("We sent a link to"), "{}", sent.body);
    let m = e.mails(&email).pop().unwrap();
    assert_eq!(m.subject(), "Your Open Cycling World account");
    assert!(m.link(&e.url("/reset/new?token=")).is_some());
    // German mails for a German browser (Accept-Language).
    let de = addr("Gus.Gipfel");
    let form = e.browser.open(&e.url("/signup")).unwrap();
    e.advance(3);
    let r = agent()
        .post(&e.url("/signup"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept-language", "de-DE,de;q=0.9,en;q=0.5")
        .header(
            "cookie",
            &format!("ocw_form_csrf={}", field(&form.body, "csrf")),
        )
        .send(&client::form(&[
            ("csrf", &field(&form.body, "csrf")),
            ("t", &field(&form.body, "t")),
            ("email", &de),
            ("password", PW),
            ("name", &rider("Gus")),
            ("age", "yes"),
        ]))
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let m = e.mails(&de).pop().unwrap();
    assert_eq!(m.subject(), "Bestätige dein Open-Cycling-World-Konto");
    assert!(m.text().contains("24 Stunden"));
}

/// The sign-up form's checks: each field named; a taken rider name.
#[test]
fn the_sign_up_form_names_what_is_wrong() {
    let e = env();
    let taken = rider("Hal");
    e.account(&addr("Hal.Hill"), &taken);
    let p = e.signup(None, "not-an-address", "short", &taken);
    assert_eq!(p.status, 422);
    for text in [
        "Enter your e-mail address",
        "at least 12 characters",
        "is taken by another rider",
    ] {
        assert!(p.body.contains(text), "{text}: {}", p.body);
    }
    let p = e.signup(
        None,
        &addr("Ivy.Interval"),
        "qwertyuiopasdfghjkl",
        &rider("Ivy"),
    );
    assert!(p.body.contains("leaked"), "{}", p.body);
    // Without the age tick.
    let form = e.browser.open(&e.url("/signup")).unwrap();
    let p = e.send(
        &form,
        "/signup",
        &[
            ("email", &addr("Jo.Jump")),
            ("password", PW),
            ("name", &rider("Jo")),
        ],
    );
    assert!(p.body.contains("16 years"), "{}", p.body);
}

/// Bots: a filled honeypot gets the usual answer and nothing happens; a
/// form sent within 2 s or after an hour, or without its CSRF token, is
/// refused; the limits per client address and per mailed address.
#[test]
fn honeypot_form_time_csrf_and_limits() {
    let e = env_with(false, |c| {
        c.rate_limit.signup_per_hour = 3;
        c.mail.as_mut().unwrap().per_address_hour = 2;
    })
    .unwrap();
    let email = addr("Kit.Kick");
    let form = e.browser.open(&e.url("/signup")).unwrap();
    let pot = e.send(
        &form,
        "/signup",
        &[
            ("email", &email),
            ("password", PW),
            ("name", &rider("Kit")),
            ("age", "yes"),
            ("website", "http://spam.example"),
        ],
    );
    assert!(pot.body.contains("We sent a link to"));
    assert!(e.mails(&email).is_empty(), "the honeypot: nothing sent");
    // Too fast.
    let form = e.browser.open(&e.url("/signup")).unwrap();
    let pairs = [
        ("csrf", field(&form.body, "csrf")),
        ("t", field(&form.body, "t")),
        ("email", email.clone()),
        ("password", PW.into()),
        ("name", rider("Kit")),
        ("age", "yes".into()),
    ];
    let p: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let fast = e.browser.submit(&e.url("/signup"), &p).unwrap();
    assert_eq!(fast.status, 403, "{}", fast.body);
    // Too late.
    e.advance(3601);
    let late = e.browser.submit(&e.url("/signup"), &p).unwrap();
    assert_eq!(late.status, 403);
    // Without the CSRF cookie (another site's form).
    let (st, _) = post(&e.url("/signup"), &client::form(&p), None);
    assert_eq!(st, 403);
    // A forged form time.
    e.advance(3);
    let mut forged = p.clone();
    let t = format!("{}.00000000000000000000000000000000", e.now() - 10);
    forged[1] = ("t", &t);
    assert_eq!(
        e.browser.submit(&e.url("/signup"), &forged).unwrap().status,
        403
    );
    // Sign-ups per client address: 3 an hour (the honeypot's sign-up an
    // hour ago no longer counts).
    let victim = addr("Ola.Overlap");
    e.account(&victim, &rider("Ola"));
    e.signup(None, &addr("Lu.Lap"), PW, &rider("Lu"));
    e.signup(None, &addr("Mo.Mile"), PW, &rider("Mo"));
    let slow = e.signup(None, &addr("Ned.Notch"), PW, &rider("Ned"));
    assert_eq!(slow.status, 429, "{}", slow.body);
    // Mails per address: 2 an hour here, the rest dropped silently.
    let n = e.mails(&victim).len();
    for _ in 0..4 {
        let page = e.browser.open(&e.url("/reset")).unwrap();
        let r = e.send(&page, "/reset", &[("email", &victim)]);
        assert!(r.body.contains("If an account uses this address"));
    }
    assert_eq!(
        e.mails(&victim).len(),
        n + 1,
        "the confirmation took one of the two"
    );
}

/// A Google sign-in whose address belongs to an e-mail account makes no
/// second account and merges nothing; signed in with the password, the
/// owner links Google; unlinking the password leaves Google.
#[test]
fn google_with_the_address_of_an_email_account_is_not_merged() {
    let e = env();
    let email = addr("Pia.Pace");
    e.account(&email, &rider("Pia"));
    e.google.set_user("google-pia-1", "Pia Pace", &email);
    let p = e.pending(Some(Provider::Google));
    let url = p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP);
    let redirect = e.browser.open_until(&url, APP).unwrap();
    let target = redirect.strip_prefix("http://127.0.0.1:5999").unwrap();
    match client::parse_callback(target, client::LOOPBACK_PATH, &p, &e.issuer) {
        Callback::Denied(err) => {
            assert!(
                err.contains("An account with this e-mail address exists"),
                "{err}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(
        e.svc
            .store()
            .find_identity(Provider::Google, "google-pia-1")
            .is_none()
    );
    // Linking with proof: signed in with the password, a link ticket.
    let s = e.sign_in(&email, PW);
    let mut lp = e.pending(Some(Provider::Google));
    let (st, b) = post(
        &e.url("/account/link"),
        &client::form(&[("code_challenge", &lp.challenge())]),
        Some(&s.access_token),
    );
    assert_eq!(st, 200, "{b}");
    lp.link_ticket = Some(serde_json::from_str::<LinkTicket>(&b).unwrap().link_ticket);
    let redirect = e
        .browser
        .open_until(&lp.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP), APP)
        .unwrap();
    let linked = e.session(&lp, &redirect);
    let u = e.userinfo(&linked);
    let ps: Vec<Provider> = u.providers.iter().map(|p| p.provider).collect();
    assert_eq!(ps, [Provider::Google, Provider::Password]);
    let notice = e.mails(&email).pop().unwrap();
    assert!(
        notice.text().contains("Google was added"),
        "{}",
        notice.text()
    );
    // Unlink the password: Google stays, the password is gone.
    let r = agent()
        .delete(&e.url("/account/providers/password"))
        .header("authorization", &format!("Bearer {}", linked.access_token))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(e.svc.email_store().password(&u.sub).unwrap().is_none());
    assert!(e.password_sign_in(&email, PW).1.is_err());
    let notice = e.mails(&email).pop().unwrap();
    assert!(notice.text().contains("was removed"), "{}", notice.text());
    // Google alone now: never the last sign-in.
    let r = agent()
        .delete(&e.url("/account/providers/google"))
        .header("authorization", &format!("Bearer {}", linked.access_token))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 409);
}

/// A Google account adds an e-mail sign-in: a link to the address, then
/// the password works; an address of another account gets no link.
#[test]
fn a_password_added_to_a_google_account() {
    let e = env();
    e.google
        .set_user("google-quin-1", "Quin Quick", &addr("Quin.Google"));
    let p = e.pending(Some(Provider::Google));
    let redirect = e
        .browser
        .open_until(&p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP), APP)
        .unwrap();
    let s = e.session(&p, &redirect);
    let email = addr("Quin.Mail");
    let (st, b) = post(
        &e.url("/account/password"),
        &client::form(&[("email", &email), ("password", PW)]),
        Some(&s.access_token),
    );
    assert_eq!(st, 202, "{b}");
    assert!(!e.has_account(&email));
    let link = e.last_link(&email, "/confirm?token=");
    let done = e.confirm(&link);
    assert!(done.body.contains("Address confirmed"), "{}", done.body);
    let s2 = e.sign_in(&email, PW);
    let u = e.userinfo(&s2);
    assert_eq!(u.sub, e.userinfo(&s).sub);
    assert_eq!(u.providers.len(), 2);
    // Another account's address: 202 and no mail.
    let other = addr("Rae.Ride");
    e.account(&other, &rider("Rae"));
    let n = e.mails(&other).len();
    e.google
        .set_user("google-sam-1", "Sam Sprint", &addr("Sam.Google"));
    let p = e.pending(Some(Provider::Google));
    let redirect = e
        .browser
        .open_until(&p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP), APP)
        .unwrap();
    let sam = e.session(&p, &redirect);
    let (st, _) = post(
        &e.url("/account/password"),
        &client::form(&[("email", &other), ("password", PW)]),
        Some(&sam.access_token),
    );
    assert_eq!(st, 202);
    assert_eq!(e.mails(&other).len(), n);
    // A weak password is refused.
    let (st, _) = post(
        &e.url("/account/password"),
        &client::form(&[("email", &addr("Sam.Mail")), ("password", "short")]),
        Some(&sam.access_token),
    );
    assert_eq!(st, 400);
}

/// The kiosk's device page takes the e-mail address and password too.
#[test]
fn the_device_page_signs_in_with_email() {
    let e = env();
    let email = addr("Tess.Tempo");
    e.account(&email, &rider("Tess"));
    let (st, b) = post(
        &e.url("/device_authorization"),
        &client::device_start_form(CLIENT_KIOSK),
        None,
    );
    assert_eq!(st, 200, "{b}");
    let d: DeviceAuthorization = serde_json::from_str(&b).unwrap();
    let page = e
        .browser
        .open(d.verification_uri_complete.as_deref().unwrap())
        .unwrap();
    assert!(page.body.contains("/device/password"), "{}", page.body);
    let wrong = e.send(
        &page,
        "/device/password",
        &[("email", &email), ("password", "wrong wrong wrong")],
    );
    assert_eq!(wrong.status, 401);
    e.advance(5);
    let done = e.send(
        &page,
        "/device/password",
        &[("email", &email), ("password", PW)],
    );
    assert!(done.body.contains("Device connected"), "{}", done.body);
    e.advance(10);
    let (st, b) = post(
        &e.url("/token"),
        &client::device_poll_form(CLIENT_KIOSK, &d.device_code),
        None,
    );
    assert_eq!(st, 200, "{b}");
}

/// Export and deletion include the e-mail data; never the hash; the
/// deletion is mailed.
#[test]
fn export_and_deletion_include_the_email_data() {
    let e = env();
    let email = addr("Uma.Uphill");
    e.account(&email, &rider("Uma"));
    let s = e.sign_in(&email, PW);
    let (st, b) = get(&e.url("/account/export"), Some(&s.access_token));
    assert_eq!(st, 200);
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["modules"]["email"]["password"]["set"], true);
    assert!(!b.contains("argon2"), "{b}");
    assert_eq!(v["account"]["identities"][0]["email"], email.as_str());
    let id = e.userinfo(&s).sub;
    let r = agent()
        .delete(&e.url("/account"))
        .header("authorization", &format!("Bearer {}", s.access_token))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    assert!(e.svc.email_store().password(&id).unwrap().is_none());
    assert!(!e.has_account(&email));
    let m = e.mails(&email).pop().unwrap();
    assert_eq!(m.subject(), "Your Open Cycling World account was deleted");
    // The address is free again.
    e.account(&email, &rider("Uma Two"));
}

/// The mailer (H4): a refused delivery (4xx) is tried again after the
/// back-off and sent once; a permanent refusal (5xx) gives up; each mail
/// goes out once.
#[test]
fn the_mailer_retries_and_sends_once() {
    let e = env();
    let email = addr("Vic.Volt");
    e.smtp.refuse(451, 1);
    e.signup(None, &email, PW, &rider("Vic"));
    let d = e.svc.deliver_mail();
    assert_eq!((d.sent, d.retried), (0, 1));
    assert!(e.smtp.to(&email).is_empty());
    assert_eq!(e.svc.deliver_mail().sent, 0, "backing off");
    e.advance(61);
    assert_eq!(e.svc.deliver_mail().sent, 1);
    assert_eq!(e.svc.deliver_mail().sent, 0, "sent once");
    assert_eq!(e.smtp.to(&email).len(), 1);
    assert_eq!(e.svc.email_store().outbox_len().unwrap(), 0);
    let other = addr("Wes.Watt");
    e.smtp.refuse(550, 1);
    e.signup(None, &other, PW, &rider("Wes"));
    assert_eq!(e.svc.deliver_mail().dropped, 1);
    assert_eq!(e.svc.email_store().outbox_len().unwrap(), 0);
}

/// A form POSTed by a page of another site (`Origin` and `Sec-Fetch-Site`
/// as the browser sets them).
fn forged(url: &str, pairs: &[(&str, &str)], origin: &str) -> (u16, String) {
    let mut r = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("origin", origin)
        .header("sec-fetch-site", "cross-site")
        .send(client::form(pairs))
        .unwrap();
    (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
}

/// The button of a mailed link's page, pressed like a browser does: the
/// page's `csrf` and `token` fields to `action`, `wait` seconds after the
/// page was shown.
fn click(e: &Env, page: &Page, action: &str, wait: i64, extra: &[(&str, &str)]) -> Page {
    e.advance(wait);
    let mut pairs = vec![
        ("csrf", field(&page.body, "csrf")),
        ("token", field(&page.body, "token")),
    ];
    pairs.extend(extra.iter().map(|(k, v)| (*k, v.to_string())));
    let p: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    e.browser.submit(&e.url(action), &p).unwrap()
}

fn link_expired(p: &Page) {
    assert_eq!(p.status, 200, "{}", p.body);
    assert!(p.body.contains("This link has expired"), "{}", p.body);
    assert!(!p.body.contains("The page expired"), "{}", p.body);
}

/// The live bug of 2026-11-30 (9.2 H5): the confirmation link opened from
/// a webmail and its one button clicked answered "The page expired – This
/// form is too old (or was sent too fast)". A mailed link's page must work
/// opened from another site, clicked at once or hours later (within the
/// link's validity, the form cookie long gone), say "already used /
/// expired" for a used or old link, and still refuse another site's form.
#[test]
fn a_mailed_link_opened_from_a_webmail_works() {
    let e = env();
    let ready = |p: &Page| {
        assert_eq!(p.status, 200, "{}", p.body);
        assert!(p.body.contains("Your account is ready"), "{}", p.body);
    };
    let sign_up = |who: &str| {
        let email = addr(who);
        let sent = e.signup(None, &email, PW, &rider(who));
        assert!(sent.body.contains("We sent a link to"), "{}", sent.body);
        e.last_link(&email, "/confirm?token=")
    };

    // Clicked at once (< 2 s): a fast click is normal for one button. The
    // link opens in a browser without our cookie (another browser, or the
    // `SameSite=Strict` cookie not sent on the webmail's navigation).
    let link = sign_up("Wren.Quick");
    e.browser.clear_cookies();
    let page = e.browser.open_from_other_site(&link).unwrap();
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("Confirm my address"), "{}", page.body);
    ready(&click(&e, &page, "/confirm", 0, &[]));
    // The same button again (back, click): already used.
    link_expired(&click(&e, &page, "/confirm", 1, &[]));

    // Clicked two hours later: the form cookie (an hour) is gone, the
    // link (24 hours) is still valid.
    let link = sign_up("Wren.Slow");
    let page = e.browser.open_from_other_site(&link).unwrap();
    e.advance(2 * 3600);
    e.browser.clear_cookies();
    ready(&click(&e, &page, "/confirm", 0, &[]));

    // Clicked after the link's 24 hours: the link page, not "too old".
    let link = sign_up("Wren.Late");
    let page = e.browser.open_from_other_site(&link).unwrap();
    link_expired(&click(&e, &page, "/confirm", 24 * 3600 + 60, &[]));

    // Another site's form with the link's fields: refused; the link stays
    // usable.
    let link = sign_up("Wren.Forged");
    let page = e.browser.open_from_other_site(&link).unwrap();
    let p = [
        ("csrf", field(&page.body, "csrf")),
        ("token", field(&page.body, "token")),
    ];
    let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (*k, v.as_str())).collect();
    for origin in ["https://mail.example.net", "null"] {
        let (st, b) = forged(&e.url("/confirm"), &p, origin);
        assert_eq!(st, 403, "{origin}: {b}");
    }
    // Another link's CSRF field: refused.
    let other = sign_up("Wren.Other");
    let other_page = e.browser.open_from_other_site(&other).unwrap();
    let wrong = [
        ("csrf", field(&other_page.body, "csrf")),
        ("token", field(&page.body, "token")),
    ];
    let wrong: Vec<(&str, &str)> = wrong.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(
        e.browser.submit(&e.url("/confirm"), &wrong).unwrap().status,
        403
    );
    ready(&click(&e, &page, "/confirm", 0, &[]));
    ready(&click(&e, &other_page, "/confirm", 0, &[]));
    // An unknown token: the link page.
    let unknown = [("csrf", "x"), ("token", "no-such-token")];
    link_expired(&e.browser.submit(&e.url("/confirm"), &unknown).unwrap());
}

/// The reset link likewise (an hour): from a webmail, saved at once or
/// 50 minutes later; after the hour the link page; another site refused.
#[test]
fn a_reset_link_opened_from_a_webmail_works() {
    // Five mails to one address within the hour here (3 by default).
    let e = env_with(false, |c| {
        let m = c.mail.as_mut().unwrap();
        m.per_address_hour = 10;
        m.per_address_day = 10;
    })
    .unwrap();
    let email = addr("Wren.Reset");
    e.account(&email, &rider("Wren"));
    let reset_link = || {
        let page = e.browser.open(&e.url("/reset")).unwrap();
        let sent = e.send(&page, "/reset", &[("email", &email)]);
        assert!(
            sent.body.contains("If an account uses this address"),
            "{}",
            sent.body
        );
        e.last_link(&email, "/reset/new?token=")
    };
    let changed = |p: &Page| {
        assert_eq!(p.status, 200, "{}", p.body);
        assert!(p.body.contains("Your password is changed"), "{}", p.body);
    };
    // At once.
    let link = reset_link();
    e.browser.clear_cookies();
    let page = e.browser.open_from_other_site(&link).unwrap();
    assert!(page.body.contains("Set a new password"), "{}", page.body);
    let pw = [("password", "copper saddle meadow")];
    changed(&click(&e, &page, "/reset/new", 0, &pw));
    link_expired(&click(&e, &page, "/reset/new", 1, &pw));
    // 50 minutes later, the cookie gone.
    let link = reset_link();
    let page = e.browser.open_from_other_site(&link).unwrap();
    e.advance(50 * 60);
    e.browser.clear_cookies();
    changed(&click(
        &e,
        &page,
        "/reset/new",
        0,
        &[("password", "amber gravel summit")],
    ));
    // After the hour.
    let link = reset_link();
    let page = e.browser.open_from_other_site(&link).unwrap();
    link_expired(&click(
        &e,
        &page,
        "/reset/new",
        3601,
        &[("password", "quiet harbour tandem")],
    ));
    // Another site's form.
    let link = reset_link();
    let page = e.browser.open_from_other_site(&link).unwrap();
    let p = [
        ("csrf", field(&page.body, "csrf")),
        ("token", field(&page.body, "token")),
        ("password", "stolen window ladder".into()),
    ];
    let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (st, b) = forged(&e.url("/reset/new"), &p, "https://mail.example.net");
    assert_eq!(st, 403, "{b}");
    e.advance(5);
    e.sign_in(&email, "amber gravel summit");
}
