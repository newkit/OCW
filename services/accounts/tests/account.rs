//! The account page and web sessions end to end (spec 9.2 H6), over HTTP
//! on the loopback interface: the backend, the fake Google and a fake SMTP
//! server in-process, [`TestBrowser`] as the user (cookies with their
//! `SameSite`, `Origin`, `Sec-Fetch-Site`, a Firefox `User-Agent`). No
//! network beyond 127.0.0.1. Made-up names only.
//!
//! The Log in page (e-mail first, *No account? Create one*, *Sign in with
//! Google*) and the *Create an account* choice for the website, the apps
//! and the device page; the website's sign-in by e-mail and by Google; the
//! session cookie's flags; CSRF and origin refusals; idle and absolute
//! expiry; rename; link Google / unlink (never the last); a new password
//! ends the other sessions; an address change confirmed by the new address;
//! the sessions list and *Sign out everywhere*; the export (no hashes);
//! deletion with a recent sign-in; "Continue as …" – on memory, and the
//! main flow on PostgreSQL with `OCW_TEST_DATABASE_URL`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use ocw_accounts::AuthService;
use ocw_accounts::config::{Config, PasswordConfig};
use ocw_accounts::fake::{FakeGoogle, FakeSmtp, Page, TestBrowser};
use ocw_auth::client::{self, Callback, PendingLogin, Session};
use ocw_auth::oidc::{DeviceAuthorization, TokenResponse};
use ocw_auth::{CLIENT_DESKTOP, CLIENT_KIOSK, Provider};

const APP: &str = "http://127.0.0.1:5999/callback";
const PW: &str = "violet tandem lighthouse";
const COOKIE: &str = "ocw_session";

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

fn env_with(pg: bool) -> Option<Env> {
    env_cfg(pg, |_| {})
}

fn env_cfg(pg: bool, more: impl FnOnce(&mut Config) + Send + 'static) -> Option<Env> {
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
        more(&mut cfg);
        let mut svc =
            AuthService::with_clock(cfg, Arc::new(move || c.load(Ordering::SeqCst))).unwrap();
        #[cfg(feature = "postgres")]
        if let Some(pg) = store {
            svc = svc
                .with_store(pg.clone())
                .with_email_store(pg.clone())
                .with_rider_store(pg.clone())
                .with_session_store(pg);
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
    env_with(false).unwrap()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into()
}

fn post(url: &str, body: &str) -> (u16, String) {
    let mut r = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .send(body)
        .unwrap();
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

/// The `value` of the text field `name` (unescaped).
fn field_value(body: &str, name: &str) -> String {
    let at = body
        .find(&format!(r#"name="{name}""#))
        .unwrap_or_else(|| panic!("no {name} in {body}"));
    let v = body[at..].find("value=\"").unwrap() + at + 7;
    let end = body[v..].find('"').unwrap() + v;
    body[v..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// The `href` of the link whose text is `text` (unescaped).
fn href(body: &str, text: &str) -> String {
    let end = body
        .find(&format!(">{text}</a>"))
        .unwrap_or_else(|| panic!("no link {text} in {body}"));
    let start = body[..end].rfind("href=\"").unwrap() + 6;
    let q = body[start..end].find('"').unwrap() + start;
    body[start..q].replace("&amp;", "&")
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

    /// Sends a form of `page` from `browser` (its hidden fields kept), a
    /// few seconds after it was shown (the e-mail forms' time).
    fn send_in(&self, b: &TestBrowser, page: &Page, action: &str, extra: &[(&str, &str)]) -> Page {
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
        b.submit(&self.url(action), &p).unwrap()
    }

    fn send(&self, page: &Page, action: &str, extra: &[(&str, &str)]) -> Page {
        self.send_in(&self.browser, page, action, extra)
    }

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

    /// A confirmed e-mail account made from the home page's *Create an
    /// account* → *Use e-mail* (in a browser of its own).
    fn account(&self, email: &str, name: &str) {
        let b = TestBrowser::new();
        let choice = b.open(&self.url("/create")).unwrap();
        assert!(choice.body.contains("Use e-mail") && choice.body.contains("Use Google"));
        let form = b.open(&href(&choice.body, "Use e-mail")).unwrap();
        let sent = self.send_in(
            &b,
            &form,
            "/signup",
            &[
                ("email", email),
                ("password", PW),
                ("name", name),
                ("age", "yes"),
            ],
        );
        assert!(sent.body.contains("Check your mail"), "{}", sent.body);
        let link = self.last_link(email, "/confirm?token=");
        let page = b.open_from_other_site(&link).unwrap();
        let done = self.send_in(&b, &page, "/confirm", &[]);
        assert!(done.body.contains("Your account is ready"), "{}", done.body);
    }

    /// Opens `/account` signed out: the Log in page.
    fn login_page(&self, b: &TestBrowser) -> Page {
        let p = b.open(&self.url("/account")).unwrap();
        assert_eq!(p.status, 200, "{}", p.body);
        assert!(p.url.contains("/authorize?"), "{}", p.url);
        p
    }

    /// Signs in to the website with e-mail and password: the account page.
    fn web_sign_in_in(&self, b: &TestBrowser, email: &str, pw: &str) -> Page {
        let login = self.login_page(b);
        let page = self.send_in(b, &login, "/login", &[("email", email), ("password", pw)]);
        assert_eq!(page.status, 200, "{}", page.body);
        page
    }

    fn web_sign_in(&self, email: &str, pw: &str) -> Page {
        self.web_sign_in_in(&self.browser, email, pw)
    }

    fn account_page(&self, b: &TestBrowser) -> Page {
        b.open(&self.url("/account")).unwrap()
    }

    /// One of the account pages (`/account/profile`, `/account/security`,
    /// `/account/data`), signed in.
    fn tab(&self, b: &TestBrowser, path: &str) -> Page {
        let p = b.open(&self.url(path)).unwrap();
        assert_eq!(p.status, 200, "{}", p.body);
        assert!(p.url.ends_with(path), "{}", p.url);
        p
    }

    /// An app's (the desktop's) sign-in with e-mail and password: its
    /// session (refresh token).
    fn app_session(&self, email: &str) -> Session {
        let b = TestBrowser::new();
        let mut r = [0u8; 96];
        getrandom::fill(&mut r).unwrap();
        let p = PendingLogin::new(&r, APP, None);
        let login = b
            .open(&p.authorize_url(&self.url("/authorize"), CLIENT_DESKTOP))
            .unwrap();
        self.advance(3);
        let redirect = b
            .submit_until(
                &self.url("/login"),
                &[
                    ("csrf", &field(&login.body, "csrf")),
                    ("t", &field(&login.body, "t")),
                    ("req", &field(&login.body, "req")),
                    ("email", email),
                    ("password", PW),
                ],
                APP,
            )
            .unwrap_or_else(|p| panic!("{}", p.body));
        self.session_of(&p, &redirect)
    }

    fn session_of(&self, p: &PendingLogin, redirect: &str) -> Session {
        let target = redirect.strip_prefix("http://127.0.0.1:5999").unwrap();
        let code = match client::parse_callback(target, client::LOOPBACK_PATH, p, &self.issuer) {
            Callback::Code(c) => c,
            other => panic!("{other:?}: {redirect}"),
        };
        let (s, b) = post(&self.url("/token"), &p.code_form(CLIENT_DESKTOP, &code));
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

    fn refresh_works(&self, s: &Session) -> bool {
        let (st, _) = post(
            &self.url("/token"),
            &client::refresh_form(CLIENT_DESKTOP, s.refresh_token.as_deref().unwrap()),
        );
        st == 200
    }

    fn id_of(&self, email: &str) -> String {
        self.svc
            .store()
            .find_identity(Provider::Password, &email.to_lowercase())
            .unwrap()
    }
}

/// The whole way from the home page: *Log in* (`/account`) → the Log in
/// page (e-mail first, *No account? Create one*, *Sign in with Google*) →
/// *Create an account* → *Use e-mail* → the form → the mail's link → the
/// account page signed in; then sign out and in again with the password.
fn website_sign_up_and_sign_in(e: &Env) {
    let login = e.login_page(&e.browser);
    let b = &login.body;
    assert!(b.contains("<title>Log in"), "{b}");
    let form = b.find(r#"name="email""#).unwrap();
    let create = b.find("No account? Create one").unwrap();
    let google = b.find("Sign in with Google").unwrap();
    assert!(
        form < create && create < google,
        "e-mail first, then create, then Google"
    );
    assert!(b.contains("Forgot your password?"));
    assert!(!b.contains("Continue as"));
    let choice = e.browser.open(&href(b, "No account? Create one")).unwrap();
    assert!(choice.body.contains("<title>Create an account"));
    let signup = e.browser.open(&href(&choice.body, "Use e-mail")).unwrap();
    assert!(signup.url.contains("/signup?req="), "{}", signup.url);
    let email = addr("Ada.Rider");
    let name = rider("Ada");
    let sent = e.send(
        &signup,
        "/signup",
        &[
            ("email", &email),
            ("password", PW),
            ("name", &name),
            ("age", "yes"),
        ],
    );
    assert!(sent.body.contains("We sent a link to"), "{}", sent.body);
    // The link opened much later (the website's sign-in long expired),
    // from the webmail: still straight to the account page, signed in.
    e.advance(3600);
    let link = e.last_link(&email, "/confirm?token=");
    let page = e.browser.open_from_other_site(&link).unwrap();
    let done = e.send(&page, "/confirm", &[]);
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.url.ends_with("/account?m=welcome"), "{}", done.url);
    assert!(
        done.body.contains("Welcome! Your account is ready"),
        "{}",
        done.body
    );
    assert!(done.body.contains(&name), "{}", done.body);
    assert!(
        e.tab(&e.browser, "/account/security")
            .body
            .contains("Firefox on Linux (this browser)")
    );
    // Sign out: the cookie is cleared, the page asks to sign in again.
    let out = e.send(&done, "/account/signout", &[]);
    assert!(out.body.contains("You are signed out"), "{}", out.body);
    assert!(e.browser.cookie(COOKIE).is_none());
    e.login_page(&e.browser);
    let back = e.web_sign_in(&email, PW);
    assert!(back.url.ends_with("/account"), "{}", back.url);
    assert!(back.body.contains("Signed in as"), "{}", back.body);
    assert!(back.body.contains(&name));
}

#[test]
fn sign_up_and_sign_in_on_the_website() {
    website_sign_up_and_sign_in(&env());
}

#[test]
fn the_website_flow_on_postgres() {
    if let Some(e) = env_with(true) {
        website_sign_up_and_sign_in(&e);
        // Sessions on PostgreSQL: listed, renamed, ended everywhere.
        let page = e.tab(&e.browser, "/account/profile");
        let renamed = rider("Ada Two");
        let r = e.send(
            &page,
            "/account/profile",
            &[("name", &renamed), ("lang", "de")],
        );
        assert!(
            r.body.contains("Saved: rider name, language of our mails."),
            "{}",
            r.body
        );
        let all = e.send(&r, "/account/signout-everywhere", &[]);
        assert!(all.body.contains("You are signed out"));
        e.login_page(&e.browser);
    }
}

/// The session cookie: `HttpOnly`, `SameSite=Lax`, `Path=/`, its lifetime;
/// only a hash is kept; a made-up or another browser's old cookie gets
/// nothing.
#[test]
fn the_session_cookie_and_its_flags() {
    let e = env();
    let email = addr("Bea.Climber");
    e.account(&email, &rider("Bea"));
    e.web_sign_in(&email, PW);
    let line = e
        .browser
        .set_cookies
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|l| l.starts_with("ocw_session=") && !l.contains("Max-Age=0"))
        .cloned()
        .unwrap();
    for flag in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=1209600"] {
        assert!(line.contains(flag), "{line}");
    }
    assert!(!line.contains("Domain"), "{line}");
    let value = e.browser.cookie(COOKIE).unwrap();
    assert!(value.len() >= 43, "256 bits");
    let id = e.id_of(&email);
    // Two: the sign-up's browser (signed in by its confirmation) and this one.
    let all = e.svc.session_store().sessions(&id).unwrap();
    assert_eq!(all.len(), 2);
    let kept: Vec<_> = all
        .iter()
        .filter(|s| s.hash == ocw_auth::token_hash(&value))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_ne!(kept[0].hash, value, "only the hash is stored");
    assert_eq!(kept[0].hash, ocw_auth::token_hash(&value));
    assert_eq!(kept[0].label, "Firefox on Linux");
    // A forged cookie: the sign-in page.
    let other = TestBrowser::new();
    other.put_cookie(
        COOKIE,
        "made-up-session-value-0123456789abcdefghijklmn",
        false,
    );
    e.login_page(&other);
    // HTTPS: the __Host- names.
    let https = AuthService::new(Config::dev("https://ocw.example.org:44433/id")).unwrap();
    assert_eq!(https.session_cookie_name(), "__Host-ocw_session");
    assert_eq!(https.login_cookie_name(), "__Host-ocw_account_login");
}

/// Every account form: refused without its CSRF token, from another site,
/// or with a token of another browser; without a session it leads to the
/// sign-in.
#[test]
fn account_forms_refuse_forgeries() {
    let e = env();
    let email = addr("Cy.Cadence");
    let name = rider("Cy");
    e.account(&email, &name);
    let page = e.web_sign_in(&email, PW);
    let session = e.browser.cookie(COOKIE).unwrap();
    let csrf = field(&page.body, "csrf");
    let forms = [
        "/account/profile",
        "/account/rider",
        "/account/signout",
        "/account/signout-everywhere",
        "/account/sessions/end",
        "/account/add-provider",
        "/account/unlink",
        "/account/add-email",
        "/account/password/change",
        "/account/email",
        "/account/language",
        "/account/export",
        "/account/delete",
        "/authorize/continue",
    ];
    let raw = |path: &str, cookies: &str, origin: Option<&str>, site: &str, body: &str| {
        let mut req = agent()
            .post(&e.url(path))
            .header("content-type", "application/x-www-form-urlencoded")
            .header("cookie", cookies)
            .header("sec-fetch-site", site);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        let mut r = req.send(body).unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    };
    let cookies = format!("{COOKIE}={session}; ocw_form_csrf={csrf}");
    let ours = e.issuer.clone();
    let body = client::form(&[("csrf", &csrf), ("name", "Mallory Mischief")]);
    for f in forms {
        // No token.
        let (st, b) = raw(
            f,
            &format!("{COOKIE}={session}"),
            Some(&ours),
            "same-origin",
            "name=x",
        );
        assert_eq!(st, 403, "{f}: {b}");
        // Another site's page (its own Origin / Sec-Fetch-Site).
        let (st, _) = raw(
            f,
            &cookies,
            Some("https://evil.example.net"),
            "cross-site",
            &body,
        );
        assert_eq!(st, 403, "{f}");
        // A token that is not the cookie's.
        let (st, _) = raw(
            f,
            &format!("{COOKIE}={session}; ocw_form_csrf=another-browsers-token-0123456789abc"),
            Some(&ours),
            "same-origin",
            &body,
        );
        assert_eq!(st, 403, "{f}");
    }
    // Nothing changed.
    assert_eq!(
        e.svc
            .store()
            .account(&e.id_of(&email))
            .unwrap()
            .display_name,
        name
    );
    // A form without a session: to the sign-in.
    let (st, _) = raw(
        "/account/rider",
        &format!("ocw_form_csrf={csrf}"),
        Some(&ours),
        "same-origin",
        &body,
    );
    assert_eq!(st, 303);
    // The account page itself is never framed or cached, no script.
    let r = agent()
        .get(&e.url("/account"))
        .header("cookie", &cookies)
        .call()
        .unwrap();
    let h = r.headers();
    assert_eq!(h.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(h.get("cache-control").unwrap(), "no-store");
    let csp = h
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.starts_with("default-src 'none'"), "{csp}");
    // Images only from our own origin: the portrait (spec 9.2.1 P4); no
    // script, nothing from elsewhere.
    assert!(
        csp.contains("img-src 'self'") && !csp.contains("script-src"),
        "{csp}"
    );
    // Fonts only from our own origin (spec 3.2.7 *Brand font*: /fonts/).
    assert!(csp.contains("font-src 'self';"), "{csp}");
}

/// The portrait on the account pages (spec 9.2.1 P2, P4, P5; Q3 (c), Q6
/// (c)): the overview shows it at once – the drawing of the rider's look on
/// our own origin while no worker renders it (no *Render again* then) –;
/// its settings are in the Profile's one form: *Show my picture* on the
/// public pages (default off) and the helmet (default off, a new look:
/// a new picture name), saved by the one *Save changes*.
#[test]
fn the_portrait_on_the_account_pages() {
    let e = env();
    let a = addr("pia");
    e.account(&a, &rider("Pia"));
    let page = e.web_sign_in(&a, PW);
    let overview = e.account_page(&e.browser);
    assert!(
        overview.body.contains(r#"<figure class="portrait">"#),
        "{}",
        page.body
    );
    assert!(overview.body.contains(r#"data-kind="drawing""#));
    assert!(
        !overview.body.contains("/account/portrait/again"),
        "no worker: no Render again"
    );
    let src = |body: &str| {
        let at = body.find(r#"<img src=""#).unwrap() + 10;
        body[at..at + body[at..].find('"').unwrap()].to_owned()
    };
    let first = src(&overview.body);
    assert!(
        first.starts_with(&e.url("/p/")) && first.ends_with("-512.svg"),
        "{first}"
    );
    let mut r = agent().get(&first).call().unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("content-type").unwrap(), "image/svg+xml");
    let svg = r.body_mut().read_to_string().unwrap();
    assert!(svg.starts_with("<svg") && !svg.contains("<script"));
    // The settings: in the Profile form, unticked.
    let profile = e.tab(&e.browser, "/account/profile");
    assert!(
        profile
            .body
            .contains(r#"name="portrait_public" value="1">"#)
    );
    assert!(
        profile
            .body
            .contains(r#"name="portrait_helmet" value="1">"#)
    );
    let id = e.id_of(&a);
    let state = |e: &Env| e.svc.portraits().store().portrait(&id).unwrap().unwrap();
    assert!(
        !state(&e).public && !state(&e).helmet,
        "both off by default"
    );
    // Show my picture: saved with the one button.
    let done = e.send(
        &profile,
        "/account/profile",
        &[("portrait", "1"), ("portrait_public", "1")],
    );
    assert!(done.body.contains("Saved: your picture."), "{}", done.body);
    assert!(state(&e).public && !state(&e).helmet);
    // The helmet on: another look, another picture name.
    let done = e.send(
        &done,
        "/account/profile",
        &[
            ("portrait", "1"),
            ("portrait_public", "1"),
            ("portrait_helmet", "1"),
        ],
    );
    assert!(done.body.contains("Saved: your picture."), "{}", done.body);
    assert!(state(&e).helmet);
    let second = src(&e.account_page(&e.browser).body);
    assert_ne!(second, first, "the helmet is part of the look");
    // The drawing with the helmet is served too (it once overflowed).
    let mut r = agent().get(&second).call().unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(r.body_mut().read_to_string().unwrap().starts_with("<svg"));
    assert_eq!(
        agent().get(&first).call().unwrap().status().as_u16(),
        404,
        "the old name"
    );
    // Both unticked again; the same again changes nothing.
    let done = e.send(&done, "/account/profile", &[("portrait", "1")]);
    assert!(!state(&e).public && !state(&e).helmet);
    let same = e.send(&done, "/account/profile", &[("portrait", "1")]);
    assert!(!same.body.contains("Saved: your picture."), "{}", same.body);
}

/// A session unused for a day ends; one used every 12 hours ends 14 days
/// after its sign-in at the latest.
#[test]
fn sessions_expire_when_idle_and_at_their_end() {
    let e = env();
    let email = addr("Dee.Descent");
    e.account(&email, &rider("Dee"));
    e.web_sign_in(&email, PW);
    e.advance(86_400 - 60);
    assert!(e.account_page(&e.browser).body.contains("Signed in as"));
    e.advance(86_400 + 1);
    e.login_page(&e.browser);
    // Used every 12 hours: still ends after 14 days.
    e.web_sign_in(&email, PW);
    for _ in 0..27 {
        e.advance(12 * 3600);
        let p = e.account_page(&e.browser);
        assert!(p.body.contains("Signed in as"), "{}", p.url);
    }
    e.advance(12 * 3600);
    e.login_page(&e.browser);
}

/// The rider name: renamed (the account's display name and its rider), a
/// taken or bad name refused with the reason.
#[test]
fn renaming_the_rider() {
    let e = env();
    let (a, b) = (addr("Eli.Echelon"), addr("Fay.Fondo"));
    let taken = rider("Fay");
    e.account(&a, &rider("Eli"));
    e.account(&b, &taken);
    e.web_sign_in(&a, PW);
    let page = e.tab(&e.browser, "/account/profile");
    let new = rider("Eli Two");
    let done = e.send(&page, "/account/profile", &[("name", &new), ("lang", "en")]);
    assert!(
        done.body.contains("Saved: rider name.") && done.url.contains("/account/profile?m=saved"),
        "{}",
        done.body
    );
    let id = e.id_of(&a);
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, new);
    assert_eq!(e.svc.rider_store().rider(&id).unwrap().unwrap().name, new);
    let refused = e.send(
        &done,
        "/account/profile",
        &[("name", &taken.to_uppercase()), ("lang", "en")],
    );
    assert_eq!(refused.status, 422);
    assert!(
        refused.body.contains("is taken by another rider"),
        "{}",
        refused.body
    );
    let bad = e.send(
        &refused,
        "/account/profile",
        &[("name", "x"), ("lang", "en")],
    );
    assert_eq!(bad.status, 422);
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, new);
    // German.
    e.browser.set_language("de-DE,de;q=0.9");
    let de = e.send(
        &bad,
        "/account/profile",
        &[("name", &taken), ("lang", "en")],
    );
    assert!(
        de.body.contains("hat schon ein anderer Fahrer"),
        "{}",
        de.body
    );
    assert!(de.body.contains("<title>Profil"), "{}", de.body);
    // The former name form still works and lands on the Profile page.
    e.browser.set_language("en");
    let page = e.tab(&e.browser, "/account/profile");
    let third = rider("Eli Three");
    let old = e.send(&page, "/account/rider", &[("name", &third)]);
    assert!(
        old.url.contains("/account/profile?m=saved") && old.body.contains("Saved: rider name."),
        "{}",
        old.url
    );
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, third);
}

/// The Profile page (spec 9.2 H6, the user's request of 2026-12-01: one
/// button saving all changes): one form saves the name and the language
/// together; a wrong field saves nothing, its error next to it; nothing
/// changed says so; a forged form changes nothing.
#[test]
fn one_save_button_saves_every_setting_or_none() {
    let e = env();
    let (a, b) = (addr("Ada.Rider"), addr("Bea.Climber"));
    let taken = rider("Bea");
    e.account(&a, &rider("Ada"));
    e.account(&b, &taken);
    e.web_sign_in(&a, PW);
    let id = e.id_of(&a);
    let page = e.tab(&e.browser, "/account/profile");
    // One form with the name and the language, one button.
    let at = page.body.find(r#"class="profile""#).unwrap();
    let form = &page.body[at..page.body[at..].find("</form>").unwrap() + at];
    assert!(form.contains(r#"name="name""#) && form.contains(r#"name="lang""#));
    assert_eq!(form.matches("<button").count(), 1);
    assert!(form.contains("Save changes"));
    assert_eq!(page.body.matches("Save changes").count(), 1);
    // Both at once.
    let name = rider("Ada Rider");
    let saved = e.send(
        &page,
        "/account/profile",
        &[("name", &name), ("lang", "de")],
    );
    assert_eq!(saved.status, 200);
    assert!(
        saved.body.contains(r#"role="status""#)
            && saved
                .body
                .contains("Saved: rider name, language of our mails."),
        "{}",
        saved.body
    );
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, name);
    assert_eq!(e.svc.rider_store().rider(&id).unwrap().unwrap().name, name);
    assert_eq!(
        e.svc.mail_lang(&id),
        Some(ocw_accounts::templates::Lang::De)
    );
    assert!(saved.body.contains(r#"<option value="de" selected>"#));
    // A taken name with a new language: nothing saved, the error at the name.
    let refused = e.send(
        &saved,
        "/account/profile",
        &[("name", &taken), ("lang", "en")],
    );
    assert_eq!(refused.status, 422);
    assert!(
        refused.body.contains("is taken by another rider"),
        "{}",
        refused.body
    );
    let name_at = refused.body.find(r#"id="name""#).unwrap();
    let err_at = refused.body.find(r#"id="name-error""#).unwrap();
    let lang_at = refused.body.find(r#"id="lang""#).unwrap();
    assert!(
        name_at < err_at && err_at < lang_at,
        "the error next to the name"
    );
    assert!(
        refused.body.contains(&format!(r#"value="{taken}""#)),
        "as typed"
    );
    assert!(
        refused.body.contains(r#"<option value="en" selected>"#),
        "as chosen"
    );
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, name);
    assert_eq!(
        e.svc.mail_lang(&id),
        Some(ocw_accounts::templates::Lang::De),
        "the language not saved either"
    );
    // A bad language with a good name: nothing saved.
    let other = rider("Ada New");
    let bad = e.send(
        &refused,
        "/account/profile",
        &[("name", &other), ("lang", "fr")],
    );
    assert_eq!(bad.status, 422);
    assert!(bad.body.contains(r#"id="lang-error""#), "{}", bad.body);
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, name);
    // Nothing changed: said so.
    let page = e.tab(&e.browser, "/account/profile");
    let same = e.send(
        &page,
        "/account/profile",
        &[("name", &name), ("lang", "de")],
    );
    assert!(
        same.body.contains("there was nothing to save"),
        "{}",
        same.body
    );
    // Only the language.
    let lang = e.send(
        &same,
        "/account/profile",
        &[("name", &name), ("lang", "en")],
    );
    assert!(
        lang.body.contains("Saved: language of our mails."),
        "{}",
        lang.body
    );
    // CSRF: another site's form, and one without the token, change nothing.
    let forged = e.send(
        &lang,
        "/account/profile",
        &[("name", "Mallory"), ("lang", "de"), ("csrf", "made-up")],
    );
    assert_eq!(forged.status, 403);
    assert!(forged.body.contains("The page expired"), "{}", forged.body);
    assert_eq!(e.svc.store().account(&id).unwrap().display_name, name);
    assert_eq!(
        e.svc.mail_lang(&id),
        Some(ocw_accounts::templates::Lang::En)
    );
}

/// The four pages (spec 9.2 H6, the user's 2026-12-01 "restructure the
/// account site"): each renders signed in with the bar and the tabs,
/// signed out each leads to the Log in page; each action lands on its
/// page.
#[test]
fn the_account_pages_and_their_tabs() {
    let e = env();
    let email = addr("Cleo.Crank");
    e.account(&email, &rider("Cleo"));
    e.web_sign_in(&email, PW);
    for (path, title, has) in [
        ("/account", "Your account", "Download OCW"),
        ("/account/profile", "Profile", "Save changes"),
        (
            "/account/security",
            "Sign-in &amp; security",
            "Sign out everywhere",
        ),
        ("/account/data", "Your data", "Download my data (JSON)"),
    ] {
        let p = e.tab(&e.browser, path);
        assert!(
            p.body.contains(&format!("<title>{title} – ")),
            "{path}: {}",
            p.body
        );
        assert!(p.body.contains(has), "{path}: {has}");
        for other in [
            "/account",
            "/account/profile",
            "/account/security",
            "/account/data",
        ] {
            assert!(
                p.body.contains(&format!(r#"href="{}""#, e.url(other))),
                "{path} → {other}"
            );
        }
        let cur = p.body.find(r#"aria-current="page""#).unwrap();
        assert!(
            p.body[..cur]
                .trim_end()
                .ends_with(&format!(r#"href="{}""#, e.url(path))),
            "{path}"
        );
        assert!(p.body.contains(r#"<a class="brand" href=""#) && p.body.contains("Sign out"));
        // Signed out: the Log in page.
        let out = TestBrowser::new();
        let l = out.open(&e.url(path)).unwrap();
        assert!(l.url.contains("/authorize?"), "{path}: {}", l.url);
    }
    // The delete page belongs to Your data.
    let d = e.tab(&e.browser, "/account/delete");
    let cur = d.body.find(r#"aria-current="page""#).unwrap();
    assert!(
        d.body[..cur]
            .trim_end()
            .ends_with(&format!(r#"href="{}""#, e.url("/account/data")))
    );
    // The former language form lands on the Profile page.
    let page = e.tab(&e.browser, "/account/profile");
    let l = e.send(&page, "/account/language", &[("lang", "de")]);
    assert!(l.url.ends_with("/account/profile?m=language"), "{}", l.url);
    // The health line of the downloads (no path, no URL).
    let (st, b) = {
        let mut r = agent().get(&e.url("/health/downloads")).call().unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    };
    assert_eq!(st, 200);
    assert!(b.contains("not configured"), "{b}");
}

/// *Download OCW* on the overview (spec 9.2 H6, the user's request of
/// 2026-12-01): the version and the links of a releases/latest.json, the
/// visitor's system first (from the User-Agent), Play in the browser, the
/// release page; the GitHub fallback while the file is missing.
#[test]
fn the_download_section_reads_latest_json() {
    let dir = std::env::temp_dir().join(format!("ocw-latest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("latest.json");
    let _ = std::fs::remove_file(&path);
    let p = path.to_string_lossy().into_owned();
    let e = env_cfg(false, move |c| {
        c.downloads.latest = Some(p);
        c.downloads.refresh_s = 60;
        c.downloads.play = Some("https://ride.example.org/".into());
    })
    .unwrap();
    let email = addr("Dot.Drafting");
    e.account(&email, &rider("Dot"));
    let page = e.web_sign_in(&email, PW);
    // Missing: the fallback.
    assert!(
        page.body.contains(
            r#"href="https://github.com/newkit/OCW/releases/latest">Download the latest release</a>"#
        ),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains(r#"href="https://ride.example.org/">Play in the browser</a>"#)
    );
    // Published: read again once refresh_s is over.
    let f = |n: &str| {
        format!(
            r#"{{"name": "OpenCyclingWorld-0.3.1-abcdef12-{n}", "sha256": "00", "size": 150000000, "url": "https://files.example.org/releases/v0.3.1/OpenCyclingWorld-0.3.1-abcdef12-{n}"}}"#
        )
    };
    let json = format!(
        r#"{{"area": "releases", "version": "v0.3.1", "updated_unix": 1, "files": [{}, {}, {}, {}, {}]}}"#,
        f("linux-x86_64.tar.xz"),
        f("macos-arm64.dmg"),
        f("windows-x86_64.zip"),
        f("x86_64.AppImage"),
        f("web.zip"),
    );
    std::fs::write(&path, json).unwrap();
    e.advance(61);
    let page = e.account_page(&e.browser);
    let b = &page.body;
    assert!(b.contains("<b>0.3.1</b>"), "{b}");
    for n in [
        "x86_64.AppImage",
        "linux-x86_64.tar.xz",
        "windows-x86_64.zip",
        "macos-arm64.dmg",
    ] {
        assert!(
            b.contains(&format!(
                r#"href="https://files.example.org/releases/v0.3.1/OpenCyclingWorld-0.3.1-abcdef12-{n}""#
            )),
            "{n}"
        );
    }
    assert!(!b.contains("web.zip"));
    assert!(b.contains(
        r#"<a href="https://github.com/newkit/OCW/releases/tag/v0.3.1">All files and release notes</a>"#
    ));
    let at = |b: &str, id: &str| b.find(&format!(r#"data-platform="{id}""#)).unwrap();
    // Firefox on Linux: Linux first.
    assert!(at(b, "linux") < at(b, "windows") && at(b, "windows") < at(b, "macos"));
    assert!(at(b, "macos") < at(b, "browser"));
    // A Mac: macOS first, the rest after.
    e.browser.set_user_agent(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15",
    );
    let mac = e.account_page(&e.browser).body;
    assert!(at(&mac, "macos") < at(&mac, "linux") && at(&mac, "linux") < at(&mac, "windows"));
    let tag = mac.find("your system").unwrap();
    assert!(tag > at(&mac, "macos") && tag < at(&mac, "linux"));
    // A phone: the browser app first.
    e.browser.set_user_agent(
        "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
    );
    let phone = e.account_page(&e.browser).body;
    assert!(at(&phone, "browser") < at(&phone, "linux"));
    // The health line names the version, not the path.
    let mut r = agent().get(&e.url("/health/downloads")).call().unwrap();
    let h = r.body_mut().read_to_string().unwrap();
    assert!(h.contains("v0.3.1") && h.contains("(file)"), "{h}");
    assert!(!h.contains(&dir.to_string_lossy().into_owned()), "{h}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Linking Google through the account page (a link ticket bound to the
/// session's account), unlinking the password, and never the last one.
#[test]
fn link_google_and_unlink_never_the_last() {
    let e = env();
    let email = addr("Gus.Gravel");
    e.account(&email, &rider("Gus"));
    e.web_sign_in(&email, PW);
    let page = e.tab(&e.browser, "/account/security");
    assert!(!page.body.contains("/account/unlink"), "only one sign-in");
    assert!(page.body.contains("cannot be removed"));
    e.google
        .set_user("google-gus-1", "Gus Gravel", &addr("Gus.Google"));
    let linked = e.send(&page, "/account/add-provider", &[("provider", "google")]);
    assert!(
        linked.url.ends_with("/account/security?m=linked"),
        "{}",
        linked.url
    );
    assert!(linked.body.contains("Google is added"), "{}", linked.body);
    let id = e.id_of(&email);
    assert_eq!(
        e.svc
            .store()
            .find_identity(Provider::Google, "google-gus-1")
            .as_deref(),
        Some(id.as_str())
    );
    assert!(
        e.mails(&email)
            .last()
            .unwrap()
            .text()
            .contains("Google was added")
    );
    // Remove the password: Google stays.
    let gone = e.send(&linked, "/account/unlink", &[("provider", "password")]);
    assert!(
        gone.body.contains("The sign-in is removed"),
        "{}",
        gone.body
    );
    assert!(e.svc.email_store().password(&id).unwrap().is_none());
    // Google alone: refused, with the reason.
    let last = e.send(&gone, "/account/unlink", &[("provider", "google")]);
    assert_eq!(last.status, 422);
    assert!(last.body.contains("cannot be removed"), "{}", last.body);
    assert!(
        e.svc
            .store()
            .find_identity(Provider::Google, "google-gus-1")
            .is_some()
    );
    // Add an e-mail sign-in again (option (c): a Google account gets a
    // password): the link, then the password works.
    let new = addr("Gus.Mail");
    let added = e.send(
        &last,
        "/account/add-email",
        &[("email", &new), ("password", PW)],
    );
    assert!(
        added.body.contains("We sent a link to the address"),
        "{}",
        added.body
    );
    let link = e.last_link(&new, "/confirm?token=");
    let p = e.browser.open_from_other_site(&link).unwrap();
    let ok = e.send(&p, "/confirm", &[]);
    assert!(ok.body.contains("Address confirmed"), "{}", ok.body);
    assert_eq!(e.id_of(&new), id);
}

/// The website's sign-in with Google: the Log in page's *Sign in with
/// Google*, and *Create an account* → *Use Google* makes the account.
#[test]
fn website_sign_in_with_google() {
    let e = env();
    e.google
        .set_user("google-hal-1", "Hal Hairpin", &addr("Hal.Google"));
    let login = e.login_page(&e.browser);
    let choice = e
        .browser
        .open(&href(&login.body, "No account? Create one"))
        .unwrap();
    let page = e.browser.open(&href(&choice.body, "Use Google")).unwrap();
    assert!(page.url.ends_with("/account"), "{}", page.url);
    assert!(page.body.contains("Hal Hairpin"), "{}", page.body);
    let id = e
        .svc
        .store()
        .find_identity(Provider::Google, "google-hal-1")
        .unwrap();
    // From the home page (no sign-in in progress): the same.
    let b2 = TestBrowser::new();
    let choice = b2.open(&e.url("/create")).unwrap();
    let page = b2.open(&href(&choice.body, "Use Google")).unwrap();
    assert!(page.body.contains("Signed in as"), "{}", page.body);
    // And the Log in page's Google button.
    let b3 = TestBrowser::new();
    let login = e.login_page(&b3);
    let page = b3.open(&href(&login.body, "Sign in with Google")).unwrap();
    assert!(page.body.contains("Hal Hairpin"));
    assert_eq!(e.svc.session_store().sessions(&id).unwrap().len(), 3);
}

/// A new password: the current one asked, every other sign-in ended (an
/// app's refresh token, another browser), this browser stays, a notice.
#[test]
fn a_new_password_ends_the_other_sessions() {
    let e = env();
    let email = addr("Ivy.Interval");
    e.account(&email, &rider("Ivy"));
    let app = e.app_session(&email);
    let other = TestBrowser::new();
    e.web_sign_in_in(&other, &email, PW);
    let page = e.web_sign_in(&email, PW);
    let wrong = e.send(
        &page,
        "/account/password/change",
        &[
            ("current", "not my password at all"),
            ("password", "copper saddle meadow"),
        ],
    );
    assert_eq!(wrong.status, 422);
    assert!(wrong.body.contains("The current password is wrong"));
    e.advance(5);
    let weak = e.send(
        &wrong,
        "/account/password/change",
        &[("current", PW), ("password", "short")],
    );
    assert_eq!(weak.status, 422);
    e.advance(5);
    let done = e.send(
        &weak,
        "/account/password/change",
        &[("current", PW), ("password", "copper saddle meadow")],
    );
    assert!(
        done.body.contains("Your password is changed"),
        "{}",
        done.body
    );
    assert!(
        e.account_page(&e.browser).body.contains("Signed in as"),
        "this browser stays"
    );
    e.login_page(&other);
    assert!(!e.refresh_works(&app), "the app is signed out");
    assert!(
        e.mails(&email)
            .last()
            .unwrap()
            .text()
            .contains("Your password was changed")
    );
    let fresh = TestBrowser::new();
    e.web_sign_in_in(&fresh, &email, "copper saddle meadow");
}

/// A new address: the current password, a link to the new address; the
/// change happens when it is opened, the old address is told.
#[test]
fn an_address_change_is_confirmed_by_the_new_address() {
    let e = env();
    let (old, new) = (addr("Jo.Jersey"), addr("Jo.NewMail"));
    e.account(&old, &rider("Jo"));
    let page = e.web_sign_in(&old, PW);
    let wrong = e.send(
        &page,
        "/account/email",
        &[("email", &new), ("current", "wrong wrong wrong")],
    );
    assert_eq!(wrong.status, 422);
    e.advance(5);
    let sent = e.send(
        &wrong,
        "/account/email",
        &[("email", &new), ("current", PW)],
    );
    assert!(
        sent.body.contains("We sent a link to the new address"),
        "{}",
        sent.body
    );
    assert!(
        e.svc
            .store()
            .find_identity(Provider::Password, &new.to_lowercase())
            .is_none()
    );
    let link = e.last_link(&new, "/confirm?token=");
    let p = e.browser.open_from_other_site(&link).unwrap();
    let ok = e.send(&p, "/confirm", &[]);
    assert!(ok.body.contains("Address changed"), "{}", ok.body);
    assert!(
        e.svc
            .store()
            .find_identity(Provider::Password, &old.to_lowercase())
            .is_none()
    );
    let id = e.id_of(&new);
    let told = e.mails(&old);
    let last = told.last().unwrap();
    assert!(
        last.text().contains("now signs in with the address"),
        "{}",
        last.text()
    );
    assert!(!last.text().contains(&new), "the new address only masked");
    // The new address signs in with the same password.
    let b = TestBrowser::new();
    e.web_sign_in_in(&b, &new, PW);
    assert_eq!(
        e.svc.session_store().sessions(&id).unwrap().len(),
        3,
        "the sign-up's browser too"
    );
}

/// The sessions list: this browser, another browser and an app, with their
/// days; one ended alone; *Sign out everywhere* ends all.
#[test]
fn the_sessions_list_and_sign_out_everywhere() {
    let e = env();
    let email = addr("Kit.Kilometre");
    e.account(&email, &rider("Kit"));
    let app = e.app_session(&email);
    let app2 = e.app_session(&email);
    let other = TestBrowser::new();
    e.web_sign_in_in(&other, &email, PW);
    e.web_sign_in(&email, PW);
    let page = e.tab(&e.browser, "/account/security");
    let b = &page.body;
    assert!(b.contains("Firefox on Linux (this browser)"), "{b}");
    assert_eq!(b.matches("Open Cycling World</b> · App").count(), 2, "{b}");
    assert_eq!(
        b.matches("/account/sessions/end").count(),
        4,
        "the other browser, the sign-up's browser, two apps – not this browser"
    );
    // End one app.
    let id = e.id_of(&email);
    let fam = &e.svc.store().families(&id)[0];
    let row = ocw_accounts::web::row_id(&fam.family);
    assert!(
        b.contains(&row) && !b.contains(&fam.family),
        "no family id on the page"
    );
    let ended = e.send(&page, "/account/sessions/end", &[("id", &row)]);
    assert!(
        ended.body.contains("That sign-in is ended"),
        "{}",
        ended.body
    );
    assert_eq!(
        [e.refresh_works(&app), e.refresh_works(&app2)]
            .iter()
            .filter(|w| **w)
            .count(),
        1
    );
    // Another account's row id does nothing.
    let other_acc = addr("Lou.Lanterne");
    e.account(&other_acc, &rider("Lou"));
    let lou_app = e.app_session(&other_acc);
    let lou_row =
        ocw_accounts::web::row_id(&e.svc.store().families(&e.id_of(&other_acc))[0].family);
    e.send(&ended, "/account/sessions/end", &[("id", &lou_row)]);
    assert!(e.refresh_works(&lou_app));
    // Everywhere.
    let page = e.account_page(&e.browser);
    let all = e.send(&page, "/account/signout-everywhere", &[]);
    assert!(all.body.contains("You are signed out"));
    e.login_page(&e.browser);
    e.login_page(&other);
    assert!(e.svc.store().families(&id).is_empty());
    assert!(e.svc.session_store().sessions(&id).unwrap().is_empty());
}

/// The export: the account, its sign-ins, the apps and browsers signed in,
/// every module – never a hash, a token, a cookie or a family id.
#[test]
fn the_export_has_the_sessions_and_no_secrets() {
    let e = env();
    let email = addr("Max.Watts");
    e.account(&email, &rider("Max"));
    let app = e.app_session(&email);
    let page = e.web_sign_in(&email, PW);
    let r = {
        let csrf = field(&page.body, "csrf");
        agent()
            .post(&e.url("/account/export"))
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "cookie",
                &format!(
                    "{COOKIE}={}; ocw_form_csrf={csrf}",
                    e.browser.cookie(COOKIE).unwrap()
                ),
            )
            .header("origin", &e.issuer)
            .header("sec-fetch-site", "same-origin")
            .send(client::form(&[("csrf", &csrf)]))
            .unwrap()
    };
    assert_eq!(r.status().as_u16(), 200);
    assert!(
        r.headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("ocw-account.json")
    );
    let mut r = r;
    let text = r.body_mut().read_to_string().unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["account"]["identities"][0]["email"], email.as_str());
    assert_eq!(
        v["modules"]["web_sessions"][0]["browser"],
        "Firefox on Linux"
    );
    assert_eq!(v["app_sign_ins"][0]["app"], CLIENT_DESKTOP);
    assert_eq!(v["modules"]["email"]["password"]["set"], true);
    let id = e.id_of(&email);
    let secrets = [
        e.browser.cookie(COOKIE).unwrap(),
        e.svc.session_store().sessions(&id).unwrap()[0].hash.clone(),
        e.svc.store().families(&id)[0].family.clone(),
        app.refresh_token.clone().unwrap(),
    ];
    for s in &secrets {
        assert!(!text.contains(s.as_str()), "{text}");
    }
    assert!(!text.contains("argon2"), "{text}");
}

/// Deleting the account: the tick, and a sign-in at most 15 minutes old –
/// the password asked again, or a new sign-in (`prompt=login`, no
/// "Continue as …") for a Google account; then everything is gone and the
/// goodbye is mailed.
#[test]
fn deletion_wants_a_recent_sign_in() {
    let e = env();
    let email = addr("Nia.Nineteen");
    e.account(&email, &rider("Nia"));
    let app = e.app_session(&email);
    e.web_sign_in(&email, PW);
    let id = e.id_of(&email);
    e.advance(16 * 60);
    let form = e.browser.open(&e.url("/account/delete")).unwrap();
    assert!(form.body.contains(r#"name="password""#), "{}", form.body);
    let no_tick = e.send(&form, "/account/delete", &[("password", PW)]);
    assert_eq!(no_tick.status, 403);
    let old = e.send(&no_tick, "/account/delete", &[("confirm", "yes")]);
    assert!(
        old.body.contains("more than 15 minutes old"),
        "{}",
        old.body
    );
    let wrong = e.send(
        &old,
        "/account/delete",
        &[("confirm", "yes"), ("password", "wrong wrong wrong")],
    );
    assert!(wrong.body.contains("The password is wrong"));
    assert!(e.svc.store().account(&id).is_some());
    e.advance(5);
    let gone = e.send(
        &wrong,
        "/account/delete",
        &[("confirm", "yes"), ("password", PW)],
    );
    assert!(
        gone.body.contains("Your account is deleted"),
        "{}",
        gone.body
    );
    assert!(e.svc.store().account(&id).is_none());
    assert!(e.svc.session_store().sessions(&id).unwrap().is_empty());
    assert!(e.svc.rider_store().rider(&id).unwrap().is_none());
    assert!(e.svc.email_store().password(&id).unwrap().is_none());
    assert!(!e.refresh_works(&app));
    assert!(e.browser.cookie(COOKIE).is_none());
    let m = e.mails(&email).pop().unwrap();
    assert_eq!(m.subject(), "Your Open Cycling World account was deleted");

    // A Google account: sign in again (prompt=login), then delete.
    e.google
        .set_user("google-ola-1", "Ola Ostrava", &addr("Ola.Google"));
    let b = TestBrowser::new();
    let login = e.login_page(&b);
    b.open(&href(&login.body, "Sign in with Google")).unwrap();
    let gid = e
        .svc
        .store()
        .find_identity(Provider::Google, "google-ola-1")
        .unwrap();
    e.advance(16 * 60);
    let form = b.open(&e.url("/account/delete")).unwrap();
    assert!(!form.body.contains(r#"name="password""#) && !form.body.contains("Delete my account"));
    let again = b.open(&href(&form.body, "Sign in again")).unwrap();
    // Google answered at once (the fake approves): back on the delete page.
    assert!(again.url.ends_with("/account/delete"), "{}", again.url);
    assert!(again.body.contains("Delete my account"), "{}", again.body);
    assert!(
        b.visited
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains("prompt=login"))
    );
    let gone = e.send_in(&b, &again, "/account/delete", &[("confirm", "yes")]);
    assert!(
        gone.body.contains("Your account is deleted"),
        "{}",
        gone.body
    );
    assert!(e.svc.store().account(&gid).is_none());
}

/// An app's sign-in in a browser signed in on the website: "Continue as …"
/// gives the app the account with one button; `prompt=login` and a browser
/// without a session do not show it. The Log in page's *No account? Create
/// one* keeps the app's sign-in through the sign-up detour.
#[test]
fn apps_continue_as_and_sign_up_from_the_login_page() {
    let e = env();
    let email = addr("Pia.Pace");
    let name = rider("Pia");
    e.account(&email, &name);
    e.web_sign_in(&email, PW);
    let mut r = [0u8; 96];
    getrandom::fill(&mut r).unwrap();
    let p = PendingLogin::new(&r, APP, None);
    let page = e
        .browser
        .open(&p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP))
        .unwrap();
    assert!(
        page.body.contains(&format!("Continue as {name}")),
        "{}",
        page.body
    );
    let redirect = e
        .browser
        .submit_until(
            &e.url("/authorize/continue"),
            &[
                ("csrf", &field(&page.body, "csrf")),
                ("req", &field(&page.body, "req")),
            ],
            APP,
        )
        .unwrap_or_else(|p| panic!("{}", p.body));
    let s = e.session_of(&p, &redirect);
    let (st, b) = {
        let mut r = agent()
            .get(&e.url("/userinfo"))
            .header("authorization", &format!("Bearer {}", s.access_token))
            .call()
            .unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
    };
    assert_eq!(st, 200);
    assert!(b.contains(&e.id_of(&email)));
    // prompt=login: no "Continue as".
    let fresh = e
        .browser
        .open(&format!(
            "{}&prompt=login",
            p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP)
        ))
        .unwrap();
    assert!(!fresh.body.contains("Continue as"));

    // A new rider in another browser: the app's Log in page → Create →
    // Use e-mail → the mail → back in the app with a code.
    let b = TestBrowser::new();
    let mut r = [0u8; 96];
    getrandom::fill(&mut r).unwrap();
    let p = PendingLogin::new(&r, APP, None);
    let login = b
        .open(&p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP))
        .unwrap();
    let choice = b
        .open(&href(&login.body, "No account? Create one"))
        .unwrap();
    assert!(choice.body.contains("I have an account"));
    let signup = b.open(&href(&choice.body, "Use e-mail")).unwrap();
    let new = addr("Quin.Quick");
    e.send_in(
        &b,
        &signup,
        "/signup",
        &[
            ("email", &new),
            ("password", PW),
            ("name", &rider("Quin")),
            ("age", "yes"),
        ],
    );
    let link = e.last_link(&new, "/confirm?token=");
    let page = b.open_from_other_site(&link).unwrap();
    e.advance(3);
    let redirect = b
        .submit_until(
            &e.url("/confirm"),
            &[
                ("csrf", &field(&page.body, "csrf")),
                ("token", &field(&page.body, "token")),
            ],
            APP,
        )
        .unwrap_or_else(|p| panic!("{}", p.body));
    e.session_of(&p, &redirect);
    // ... and with Google from the same choice page.
    e.google
        .set_user("google-rae-1", "Rae Ride", &addr("Rae.Google"));
    let b = TestBrowser::new();
    let mut r = [0u8; 96];
    getrandom::fill(&mut r).unwrap();
    let p = PendingLogin::new(&r, APP, None);
    let login = b
        .open(&p.authorize_url(&e.url("/authorize"), CLIENT_DESKTOP))
        .unwrap();
    let choice = b
        .open(&href(&login.body, "No account? Create one"))
        .unwrap();
    let redirect = b
        .open_until(&href(&choice.body, "Use Google"), APP)
        .unwrap();
    e.session_of(&p, &redirect);
    assert!(
        e.svc
            .store()
            .find_identity(Provider::Google, "google-rae-1")
            .is_some()
    );
}

/// Spec 9.2 *Sign-in from the account page*: the signed-in page makes a
/// one-time sign-in code per app kind – the browser app's in its link's
/// fragment, the desktop's and a device's on a page; `/token` exchanges it
/// once, within 2 minutes, only for the kind of app it was made for, for
/// the account that made it: Ada's page → Ada, then Ada out and Bea in on
/// the same browser → Bea.
#[test]
fn one_time_sign_in_codes_from_the_account_page() {
    let e = env_cfg(false, |c| {
        c.ride_app = Some("https://ride.example.org/".into())
    })
    .unwrap();
    let ada = addr("Ada.Rider");
    let bea = addr("Bea.Climber");
    e.account(&ada, &rider("Ada"));
    e.account(&bea, &rider("Bea"));
    let b = TestBrowser::new();
    let make = |page: &Page, app: &str| -> Result<String, Page> {
        b.submit_until(
            &e.url("/account/signin-code"),
            &[("csrf", &field(&page.body, "csrf")), ("app", app)],
            "https://ride.example.org/",
        )
    };
    let exchange =
        |client: &str, code: &str| post(&e.url("/token"), &client::signin_code_form(client, code));
    let sub_of = |body: &str| {
        let t: TokenResponse = serde_json::from_str(body).unwrap();
        let mut r = agent()
            .get(&e.url("/userinfo"))
            .header("authorization", &format!("Bearer {}", t.access_token))
            .call()
            .unwrap();
        r.body_mut().read_to_string().unwrap()
    };
    let code_of_fragment = |to: &str| to.split_once("#signin=").unwrap().1.to_owned();
    let page = e.web_sign_in_in(&b, &ada, PW);
    // Web: the fragment; once, for the browser app only.
    let to = make(&page, "web").unwrap_or_else(|p| panic!("{}", p.body));
    assert!(to.starts_with("https://ride.example.org/#signin="), "{to}");
    let code = code_of_fragment(&to);
    let (st, body) = exchange(CLIENT_DESKTOP, &code);
    assert_eq!(st, 400, "a browser code is not the desktop's: {body}");
    assert!(body.contains("another app"), "{body}");
    let (st, body) = exchange(ocw_auth::CLIENT_WEB, &code);
    assert_eq!(st, 400, "a refused attempt used it up: {body}");
    let to = make(&page, "web").unwrap();
    let code = code_of_fragment(&to);
    let (st, body) = exchange(ocw_auth::CLIENT_WEB, &code.to_lowercase());
    assert_eq!(st, 200, "{body}");
    assert!(sub_of(&body).contains(&e.id_of(&ada)));
    let (st, body) = exchange(ocw_auth::CLIENT_WEB, &code);
    assert_eq!(st, 400, "single use: {body}");
    assert!(body.contains("used already or has expired"), "{body}");
    // Expired after 2 minutes.
    let code = code_of_fragment(&make(&page, "web").unwrap());
    e.advance(121);
    let (st, _) = exchange(ocw_auth::CLIENT_WEB, &code);
    assert_eq!(st, 400, "expired");
    // Desktop: a page with the ocw:// link, the code and the command line.
    let page = e.account_page(&b);
    let desk = make(&page, "desktop").unwrap_err();
    assert_eq!(desk.status, 200);
    let link = href(&desk.body, "Open Open Cycling World");
    let code = client::signin_code_of_link(&link).unwrap();
    assert!(desk.body.contains(&format!("--signin-code {code}")));
    let (st, body) = exchange(CLIENT_DESKTOP, &code);
    assert_eq!(st, 200, "{body}");
    assert!(sub_of(&body).contains(&e.id_of(&ada)));
    // Device: the code as text (typed with dashes) and a QR code; any app.
    let dev = make(&e.account_page(&b), "device").unwrap_err();
    assert!(dev.body.contains("<svg"), "{}", dev.body);
    let shown = dev
        .body
        .split("<b>")
        .nth(1)
        .unwrap()
        .split("</b>")
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(shown.len(), 14, "{shown}");
    let (st, body) = exchange(CLIENT_KIOSK, &shown);
    assert_eq!(st, 200, "{body}");
    // Ada signs out on the page, Bea signs in: Bea's codes are Bea's.
    let page = e.account_page(&b);
    e.send_in(&b, &page, "/account/signout", &[]);
    let page = e.web_sign_in_in(&b, &bea, PW);
    let code = code_of_fragment(&make(&page, "web").unwrap());
    let (st, body) = exchange(ocw_auth::CLIENT_WEB, &code);
    assert_eq!(st, 200, "{body}");
    let who = sub_of(&body);
    assert!(
        who.contains(&e.id_of(&bea)) && !who.contains(&e.id_of(&ada)),
        "{who}"
    );
    // Signed out, no code: the form goes to the sign-in.
    let page = e.account_page(&b);
    e.send_in(&b, &page, "/account/signout", &[]);
    let out = b.submit(
        &e.url("/account/signin-code"),
        &[("csrf", &field(&page.body, "csrf")), ("app", "web")],
    );
    assert!(out.map(|p| !p.url.contains("#signin=")).unwrap_or(true));
}

/// The device page is the Log in page too: e-mail first, *No account?
/// Create one* keeps the device's code through the sign-up.
#[test]
fn the_device_page_logs_in_and_signs_up() {
    let e = env();
    let (st, b) = post(
        &e.url("/device_authorization"),
        &client::device_start_form(CLIENT_KIOSK),
    );
    assert_eq!(st, 200, "{b}");
    let d: DeviceAuthorization = serde_json::from_str(&b).unwrap();
    let page = e
        .browser
        .open(d.verification_uri_complete.as_deref().unwrap())
        .unwrap();
    let body = &page.body;
    let form = body.find("/device/password").unwrap();
    let create = body.find("No account? Create one").unwrap();
    let google = body.find("Sign in with Google").unwrap();
    assert!(form < create && create < google, "{body}");
    let choice = e
        .browser
        .open(&href(body, "No account? Create one"))
        .unwrap();
    let signup = e.browser.open(&href(&choice.body, "Use e-mail")).unwrap();
    let email = addr("Sam.Sprint");
    e.send(
        &signup,
        "/signup",
        &[
            ("email", &email),
            ("password", PW),
            ("name", &rider("Sam")),
            ("age", "yes"),
        ],
    );
    let link = e.last_link(&email, "/confirm?token=");
    let p = e.browser.open_from_other_site(&link).unwrap();
    let done = e.send(&p, "/confirm", &[]);
    assert!(done.body.contains("Device connected"), "{}", done.body);
    e.advance(10);
    let (st, b) = post(
        &e.url("/token"),
        &client::device_poll_form(CLIENT_KIOSK, &d.device_code),
    );
    assert_eq!(st, 200, "{b}");
}

/// German on the Accept-Language: the account page and its notes.
#[test]
fn the_account_page_speaks_german() {
    let e = env();
    let email = addr("Tess.Tempo");
    e.account(&email, &rider("Tess"));
    e.browser.set_language("de-DE,de;q=0.9,en;q=0.5");
    let page = e.web_sign_in(&email, PW);
    for w in [
        "<html lang=\"de\">",
        "Dein Konto",
        "Übersicht",
        "OCW herunterladen",
    ] {
        assert!(page.body.contains(w), "{w}: {}", page.body);
    }
    let sec = e.tab(&e.browser, "/account/security");
    for w in [
        "Wo du angemeldet bist",
        "Überall abmelden",
        "dieser Browser",
    ] {
        assert!(sec.body.contains(w), "{w}: {}", sec.body);
    }
    assert!(
        e.tab(&e.browser, "/account/data")
            .body
            .contains("Konto löschen")
    );
    let profile = e.tab(&e.browser, "/account/profile");
    assert!(profile.body.contains("Änderungen speichern"));
    let name = field_value(&profile.body, "name");
    let lang = e.send(
        &profile,
        "/account/profile",
        &[("name", &name), ("lang", "de")],
    );
    assert!(
        lang.body.contains("Gespeichert: Sprache unserer Mails."),
        "{}",
        lang.body
    );
    assert_eq!(
        e.svc.mail_lang(&e.id_of(&email)),
        Some(ocw_accounts::templates::Lang::De)
    );
}

/// Spec 9.2.1 P5: signed in, the account page shows under the rider the
/// hearts, and once the workshop was opened the bikes and the one on the
/// stand – reading it books nothing – and the *Workshop* / *Dressing room*
/// buttons open the configured browser app with `return=` this page.
/// Without `ride_app` there are no buttons.
#[test]
fn the_account_page_shows_the_rider_summary_and_the_workshop_links() {
    let e = env_cfg(false, |c| {
        c.ride_app = Some("https://ride.example.org/".into())
    })
    .unwrap();
    let email = addr("Uma.Uphill");
    let name = rider("Uma");
    e.account(&email, &name);
    let page = e.web_sign_in(&email, PW);
    let ret: String =
        form_urlencoded::byte_serialize(format!("{}/account", e.issuer).as_bytes()).collect();
    // One button for both (the user, 2026-12-01: "combine workshop and
    // dressing room as one button in the account page"): the room.
    // A form that makes a one-time sign-in code (spec 9.2), then goes to
    // the browser app's workshop with it.
    assert!(
        page.body.contains(r#"name="open" value="workshop""#),
        "{}",
        page.body
    );
    assert!(!page.body.contains(r#"value="mirror""#), "{}", page.body);
    assert!(page.body.contains(">Workshop &amp; dressing room</button>"));
    let at = page.body.find(r#"value="workshop""#).unwrap();
    let start = page.body[..at].rfind("<form").unwrap();
    let form = &page.body[start..at + page.body[at..].find("</form>").unwrap()];
    let to = e
        .browser
        .submit_until(
            &e.url("/account/signin-code"),
            &[
                ("csrf", &field(form, "csrf")),
                ("app", "web"),
                ("open", "workshop"),
            ],
            "https://ride.example.org/",
        )
        .unwrap_or_else(|p| panic!("{}", p.body));
    assert!(
        to.starts_with(&format!(
            "https://ride.example.org/?open=workshop&return={ret}#signin="
        )),
        "{to}"
    );
    // The workshop never opened: no garage, and reading started none.
    let id = e.id_of(&email);
    assert!(!page.body.contains("On the stand"), "{}", page.body);
    assert_eq!(e.svc.hearts(&id), Some(0));
    // The app opened it (GET /workshop): the bikes and the one on the stand.
    let ws = ocw_accounts::workshop::Workshop::new(e.svc.clone());
    let state = ws.state_of(&id, &name).unwrap();
    let hearts = e.svc.hearts(&id);
    let again = e.browser.open(&e.url("/account")).unwrap();
    let active = state
        .garage
        .bikes
        .iter()
        .find(|b| b.id == state.garage.active)
        .unwrap();
    for w in [
        format!("Bikes</span> <b>{}</b>", state.garage.bikes.len()),
        format!(
            "On the stand</span> <b>{}</b>",
            ocw_accounts::workshop::bike_label(active)
        ),
        format!("Hearts</span> <b>{}</b>", state.hearts),
    ] {
        assert!(again.body.contains(&w), "{w}: {}", again.body);
    }
    assert_eq!(e.svc.hearts(&id), hearts, "the page only reads");
    // The same in German.
    e.browser.set_language("de-DE,de;q=0.9");
    let de = e.browser.open(&e.url("/account")).unwrap();
    assert!(de.body.contains(">Werkstatt &amp; Umkleide</button>"));
    // No ride_app: no buttons, the note says where the workshop is.
    let plain = env();
    let other = addr("Vic.Velo");
    plain.account(&other, &rider("Vic"));
    let p = plain.web_sign_in(&other, PW);
    assert!(
        !p.body.contains(r#"value="workshop""#) && p.body.contains("in the apps"),
        "{}",
        p.body
    );
}
