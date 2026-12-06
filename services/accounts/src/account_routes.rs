//! The account pages' HTTP side (spec 9.2 H6): the four pages (`/account`
//! Overview, `/account/profile`, `/account/security`, `/account/data`) and
//! their forms, the website's sign-in (`/account/callback`,
//! `/account/reauth`) and "Continue as …" (`/authorize/continue`). After
//! an action the browser goes back to the page of its form (the notice
//! decides: [`Tab::of_notice`]); the old form paths (`/account/rider`,
//! `/account/language`) still work and land on the Profile page.
//!
//! Every form is checked like the other pages' (`routes::csrf_ok`: the
//! `SameSite=Strict` cookie against the field, our `Origin` /
//! `Sec-Fetch-Site`) and needs the web session (`__Host-ocw_session`,
//! `SameSite=Lax`); a form without a session leads to the sign-in. The
//! state of a sign-in is bound to the browser by a cookie. Store calls
//! block, so each handler runs on a blocking thread.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ocw_auth::Provider;

use crate::account_page::{self, AccountView, DownloadView, Extras, Shell, Tab};
use crate::downloads::Platform;
use crate::routes::{
    blocking, callback_response, cookie, csrf_ok, form_cookie_name, form_csrf, html, internal,
    lang, no_store, with_csrf,
};
use crate::service::AuthService;
use crate::templates::Lang;
use crate::web::{DeleteFail, WebCallback, WebPurpose, WebSession, browser_label};

type Svc = State<Arc<AuthService>>;
type Pairs = Vec<(String, String)>;

/// The account page's routes (the shared paths `/account`, `/account/rider`
/// and `/account/export` are in `routes::router` with the API's methods).
pub fn routes() -> Router<Arc<AuthService>> {
    Router::new()
        .route("/account/callback", get(callback))
        .route("/account/reauth", get(reauth))
        .route("/account/signout", post(sign_out))
        .route("/account/signin-code", post(signin_code))
        .route("/account/signout-everywhere", post(sign_out_everywhere))
        .route("/account/sessions/end", post(end_row))
        .route("/account/add-provider", post(add_provider))
        .route("/account/unlink", post(unlink))
        .route("/account/add-email", post(add_email))
        .route("/account/password/change", post(change_password))
        .route("/account/email", post(change_email))
        .route("/account/language", post(language))
        .route("/account/profile", get(profile_page).post(save_profile))
        // The portrait's *Render again* (spec 9.2.1 P4 / P5).
        .route("/account/portrait/again", post(render_again))
        .route("/account/security", get(security_page))
        .route("/account/data", get(data_page))
        .route("/health/downloads", get(downloads_health))
        .route("/account/delete", get(delete_page).post(delete))
        .route("/authorize/continue", post(continue_as))
        .route("/create", get(create_page))
        .route("/create/google", get(create_google))
}

fn t<'a>(lang: Lang, en: &'a str, de: &'a str) -> &'a str {
    match lang {
        Lang::En => en,
        Lang::De => de,
    }
}

fn secure(svc: &AuthService) -> &'static str {
    if svc.issuer().starts_with("https://") {
        "; Secure"
    } else {
        ""
    }
}

fn set_cookie(r: &mut Response, v: String) {
    if let Ok(v) = HeaderValue::from_str(&v) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
}

/// The session cookie: `HttpOnly`, `SameSite=Lax` (a link from the home
/// page or the way back from Google carries it), `Path=/`, `Secure` on
/// HTTPS (`__Host-`); it lasts as long as the session at most.
fn session_cookie(svc: &AuthService, id: &str) -> String {
    format!(
        "{}={id}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        svc.session_cookie_name(),
        svc.config().tokens.web_max_s,
        secure(svc)
    )
}

fn clear_session(svc: &AuthService, r: &mut Response) {
    set_cookie(
        r,
        format!(
            "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
            svc.session_cookie_name(),
            secure(svc)
        ),
    );
}

/// A 303 to `url` (after a form), never cached.
fn see_other(url: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(url) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    no_store(r)
}

/// The page an action's notice belongs to, with the notice
/// (`None`: the overview).
fn account_url(svc: &AuthService, notice: Option<&str>) -> String {
    match notice {
        Some(m) => format!("{}{}?m={m}", svc.issuer(), Tab::of_notice(m).path()),
        None => format!("{}/account", svc.issuer()),
    }
}

/// *Saved* on the Profile page with the fields that changed.
fn saved_url(svc: &AuthService, changed: &[&str]) -> String {
    if changed.is_empty() {
        account_url(svc, Some("unchanged"))
    } else {
        format!(
            "{}{}?m=saved&changed={}",
            svc.issuer(),
            Tab::Profile.path(),
            changed.join(",")
        )
    }
}

/// Starts the website's sign-in (the choice page: e-mail or Google, the
/// user's decision of 2026-12-01: no provider preselected) with the
/// browser's state cookie.
fn start(
    svc: &AuthService,
    purpose: WebPurpose,
    provider: Option<Provider>,
    account: Option<&str>,
) -> Response {
    match svc.web_login(purpose, provider, account) {
        Ok((state, url)) => {
            let mut r = see_other(&url);
            set_cookie(
                &mut r,
                format!(
                    "{}={state}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
                    svc.login_cookie_name(),
                    svc.config().tokens.login_s,
                    secure(svc)
                ),
            );
            r
        }
        Err(e) => {
            tracing::warn!(error = %e, "account page: sign-in not started");
            internal()
        }
    }
}

fn session_of(
    svc: &AuthService,
    headers: &HeaderMap,
) -> Option<(WebSession, crate::store::Account)> {
    svc.web_session(cookie(headers, svc.session_cookie_name()).as_deref())
}

fn get_field<'a>(form: &'a Pairs, k: &str) -> Option<&'a str> {
    form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn expired(l: Lang, svc: &AuthService) -> Response {
    let mut r = html(
        StatusCode::FORBIDDEN,
        account_page::note(
            l,
            ("The page expired", "Die Seite ist abgelaufen"),
            (
                "This form could not be checked (too old, or sent from another site). Open the account page again and try once more.",
                "Dieses Formular konnte nicht geprüft werden (zu alt oder von einer anderen Seite geschickt). Öffne die Kontoseite erneut und versuche es noch einmal.",
            ),
            Some((&account_url(svc, None), "Your account", "Dein Konto")),
        ),
    );
    r.headers_mut().remove(header::SET_COOKIE);
    r
}

/// The checks of every account form: the CSRF token and our origin, then
/// the session. `Err`: the answer (expired, or the way to the sign-in).
fn guard(
    svc: &AuthService,
    headers: &HeaderMap,
    form: &Pairs,
) -> Result<(WebSession, crate::store::Account), Box<Response>> {
    let l = lang(headers);
    if !csrf_ok(svc, headers, form_cookie_name(svc), get_field(form, "csrf")) {
        return Err(Box::new(expired(l, svc)));
    }
    session_of(svc, headers).ok_or_else(|| Box::new(see_other(&account_url(svc, None))))
}

/// The 9.2.1 parts of the page (P5): the garage read-only and the
/// buttons into the browser app (config `ride_app`; back to this page).
fn extras(svc: &AuthService, account: &str) -> Extras {
    // The portrait (P4): the rendered PNG of the current look, or its
    // drawing while the worker renders it (on our origin: `img-src 'self'`).
    let portrait = svc.portraits().state(svc, account).map(|p| {
        let drawing = p.kind == ocw_account_api::portrait::PortraitKind::Drawing;
        account_page::PortraitView {
            src: p.url_512,
            drawing,
            rendering: p.rendering,
            render_again: svc.portraits().worker(),
            public: p.public,
            helmet: p.helmet,
        }
    });
    Extras {
        portrait,
        ride_links: svc
            .config()
            .ride_app
            .as_deref()
            .map(|app| account_page::ride_links(app, &account_url(svc, None))),
        garage: crate::workshop::garage_summary(svc.workshop_store().as_ref(), account, svc.now()),
    }
}

/// The bar and tabs of every account page.
fn shell(svc: &AuthService, headers: &HeaderMap, csrf: &str, name: &str) -> Shell {
    Shell {
        lang: lang(headers),
        base: svc.issuer().to_owned(),
        home: account_page::home_of(svc.issuer()),
        csrf: csrf.to_owned(),
        name: name.to_owned(),
    }
}

/// The Profile form as typed (shown again after an error).
#[derive(Default)]
struct Typed {
    name: Option<String>,
    lang: Option<String>,
}

/// A page (`tab`) for this session, with a notice or errors.
#[allow(clippy::too_many_arguments)]
fn render(
    svc: &AuthService,
    headers: &HeaderMap,
    tab: Tab,
    s: &WebSession,
    a: crate::store::Account,
    notice: Option<String>,
    errors: Vec<(&'static str, String)>,
    typed: Typed,
) -> Response {
    let l = lang(headers);
    let csrf = form_csrf(svc, headers);
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let download = (tab == Tab::Overview).then(|| DownloadView {
        offer: svc
            .downloads
            .offer(svc.now(), svc.config().ride_app.as_deref()),
        first: Platform::of_agent(
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok()),
        ),
    });
    let v = AccountView {
        shell: shell(svc, headers, &csrf, &a.display_name),
        tab,
        rows: svc.session_rows(s),
        hearts: svc.hearts(&a.id),
        google: svc.providers().contains(&Provider::Google),
        email_accounts: svc.email_accounts(),
        mail_lang: svc.mail_lang(&a.id).unwrap_or(l),
        account: a,
        notice,
        errors,
        name_typed: typed.name,
        lang_typed: typed.lang,
        extras: extras(svc, &s.account),
        download,
    };
    with_csrf(svc, &csrf, html(status, account_page::account(&v)))
}

/// The notice of `?m=…` (`saved` with `changed=…`).
fn notice_of(l: Lang, q: Option<&str>) -> Option<String> {
    let q = q?;
    let get = |k: &str| {
        form_urlencoded::parse(q.as_bytes())
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    match get("m")?.as_str() {
        "saved" => Some(account_page::saved(l, &get("changed").unwrap_or_default())),
        m => account_page::notice(l, m).map(str::to_owned),
    }
}

/// `GET` of an account page: the page, or the sign-in when signed out.
async fn show(svc: Arc<AuthService>, headers: HeaderMap, q: Option<String>, tab: Tab) -> Response {
    blocking(move || {
        let Some((s, a)) = session_of(&svc, &headers) else {
            return start(&svc, WebPurpose::SignIn, None, None);
        };
        let notice = notice_of(lang(&headers), q.as_deref());
        render(
            &svc,
            &headers,
            tab,
            &s,
            a,
            notice,
            Vec::new(),
            Typed::default(),
        )
    })
    .await
    .unwrap_or_else(internal)
}

/// `GET /account`: the overview.
pub(crate) async fn account_page(
    State(svc): Svc,
    headers: HeaderMap,
    RawQuery(q): RawQuery,
) -> Response {
    show(svc, headers, q, Tab::Overview).await
}

/// `GET /account/profile`.
async fn profile_page(State(svc): Svc, headers: HeaderMap, RawQuery(q): RawQuery) -> Response {
    show(svc, headers, q, Tab::Profile).await
}

/// `GET /account/security`.
async fn security_page(State(svc): Svc, headers: HeaderMap, RawQuery(q): RawQuery) -> Response {
    show(svc, headers, q, Tab::Security).await
}

/// `GET /account/data`.
async fn data_page(State(svc): Svc, headers: HeaderMap, RawQuery(q): RawQuery) -> Response {
    show(svc, headers, q, Tab::Data).await
}

/// `GET /health/downloads`: whether *Download OCW* has the release (a
/// line without a path or URL; signed out, for the deploy's check).
async fn downloads_health(State(svc): Svc) -> Response {
    blocking(move || {
        let mut r = (StatusCode::OK, svc.downloads.health(svc.now())).into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r
    })
    .await
    .unwrap_or_else(internal)
}

/// `POST /account/profile`: *Save changes* – every plain setting at once
/// (the rider name, the mails' language); nothing is saved while a field
/// is wrong.
async fn save_profile(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let fields = crate::web::ProfileForm {
            name: get_field(form, "name"),
            lang: get_field(form, "lang"),
            // The picture's settings (9.2.1 Q3, Q6): ticked or not, when
            // the form had them.
            portrait: get_field(form, "portrait").map(|_| {
                (
                    get_field(form, "portrait_public").is_some(),
                    get_field(form, "portrait_helmet").is_some(),
                )
            }),
        };
        match svc.web_save_profile(&s.account, &a.display_name, fields, lang(h)) {
            Ok(changed) => see_other(&saved_url(svc, &changed)),
            Err(errors) => {
                let typed = Typed {
                    name: fields.name.map(str::to_owned),
                    lang: fields.lang.map(str::to_owned),
                };
                render(svc, h, Tab::Profile, &s, a, None, errors, typed)
            }
        }
    })
    .await
}

/// `POST /account/portrait/again`: *Render again* – the portrait rendered
/// anew soon (at most once a minute), back to the overview.
async fn render_again(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, _, _, s, _| {
        svc.portraits().render_again(svc, &s.account);
        see_other(&account_url(svc, Some("portrait")))
    })
    .await
}

/// `GET /account/callback`: the end of the website's sign-in.
async fn callback(State(svc): Svc, headers: HeaderMap, RawQuery(q): RawQuery) -> Response {
    let s2 = svc.clone();
    blocking(move || {
        let svc = s2;
        let l = lang(&headers);
        let current = session_of(&svc, &headers).map(|(s, _)| s);
        let bound = cookie(&headers, svc.login_cookie_name());
        let label = browser_label(headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()));
        let r = svc.web_callback(q.as_deref().unwrap_or_default(), bound.as_deref(), current.as_ref(), &label);
        let mut resp = match r {
            WebCallback::SignedIn(id) => {
                let mut r = see_other(&account_url(&svc, None));
                set_cookie(&mut r, session_cookie(&svc, &id));
                r
            }
            WebCallback::Done(WebPurpose::Reauth) => see_other(&format!("{}/account/delete", svc.issuer())),
            WebCallback::Done(_) => see_other(&account_url(&svc, Some("linked"))),
            WebCallback::Failed(why) => html(
                StatusCode::OK,
                account_page::note(
                    l,
                    ("Not signed in", "Nicht angemeldet"),
                    (&why, &why),
                    Some((&account_url(&svc, None), "Try again", "Noch einmal versuchen")),
                ),
            ),
            WebCallback::Expired => html(
                StatusCode::OK,
                account_page::note(
                    l,
                    ("Sign-in expired", "Anmeldung abgelaufen"),
                    (
                        "This sign-in has expired or was started in another browser.",
                        "Diese Anmeldung ist abgelaufen oder wurde in einem anderen Browser begonnen.",
                    ),
                    Some((&account_url(&svc, None), "Sign in", "Anmelden")),
                ),
            ),
        };
        // The state cookie has done its job.
        set_cookie(
            &mut resp,
            format!(
                "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
                svc.login_cookie_name(),
                secure(&svc)
            ),
        );
        resp
    })
    .await
    .unwrap_or_else(internal)
}

/// `GET /account/reauth`: a new sign-in in this session (before deleting
/// the account): `prompt=login`, so no "Continue as …".
async fn reauth(State(svc): Svc, headers: HeaderMap) -> Response {
    let s2 = svc.clone();
    blocking(move || match session_of(&s2, &headers) {
        Some((s, a)) => {
            // An account without a password signs in again where it can:
            // straight to its provider (Google); otherwise the Log in page.
            let has = |p: Provider| a.identities.iter().any(|i| i.provider == p);
            let provider =
                (!has(Provider::Password) && has(Provider::Google)).then_some(Provider::Google);
            start(&s2, WebPurpose::Reauth, provider, Some(&s.account))
        }
        None => start(&s2, WebPurpose::SignIn, None, None),
    })
    .await
    .unwrap_or_else(internal)
}

/// Runs a form's action with its checks on a blocking thread.
async fn act(
    svc: Arc<AuthService>,
    headers: HeaderMap,
    form: Pairs,
    f: impl FnOnce(&AuthService, &HeaderMap, &Pairs, WebSession, crate::store::Account) -> Response
    + Send
    + 'static,
) -> Response {
    blocking(move || match guard(&svc, &headers, &form) {
        Ok((s, a)) => f(&svc, &headers, &form, s, a),
        Err(r) => *r,
    })
    .await
    .unwrap_or_else(internal)
}

/// `POST /account/signin-code` (spec 9.2 *Sign-in from the account
/// page*): a one-time sign-in code for this account and the app asked
/// for (`app` = `web` / `desktop` / `device`; `open` = `workshop` /
/// `mirror` for the browser app's workshop). The browser app gets it in
/// its link's fragment (a 303 there); the desktop and other devices get
/// a page with the code.
async fn signin_code(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    use crate::signin_code::AppKind;
    act(svc, headers, form, |svc, h, form, s, _| {
        let l = lang(h);
        let kind = get_field(form, "app")
            .and_then(AppKind::parse)
            .unwrap_or(AppKind::Device);
        let open = get_field(form, "open").filter(|o| matches!(*o, "workshop" | "mirror"));
        let app = svc.config().ride_app.clone();
        if kind == AppKind::Web && app.is_none() {
            return html(
                StatusCode::NOT_FOUND,
                account_page::note(
                    l,
                    ("Not offered here", "Hier nicht angeboten"),
                    (
                        "This server names no browser app.",
                        "Dieser Server nennt keine Browser-App.",
                    ),
                    Some((
                        &account_url(svc, None),
                        "Back to my account",
                        "Zurück zu meinem Konto",
                    )),
                ),
            );
        }
        let code = svc.new_signin_code(&s.account, kind, s.auth_time);
        let back = account_url(svc, None);
        match kind {
            AppKind::Web => see_other(&account_page::web_launch(
                app.as_deref().unwrap_or_default(),
                open,
                &back,
                &code,
            )),
            AppKind::Desktop => html(StatusCode::OK, account_page::desktop_code_page(l, &code)),
            AppKind::Device => {
                // A phone scans the browser app's link with the code; a
                // kiosk types the code.
                let qr = app
                    .as_deref()
                    .map(|a| account_page::web_launch(a, None, &back, &code))
                    .unwrap_or_else(|| crate::signin_code::shown(&code));
                html(
                    StatusCode::OK,
                    account_page::device_code_page(l, &code, &qr),
                )
            }
        }
    })
    .await
}

async fn sign_out(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, _, s, _| {
        svc.web_sign_out(&s);
        signed_out(svc, lang(h))
    })
    .await
}

fn signed_out(svc: &AuthService, l: Lang) -> Response {
    let mut r = html(
        StatusCode::OK,
        account_page::note(
            l,
            ("You are signed out", "Du bist abgemeldet"),
            (
                "This browser is signed out of your account.",
                "Dieser Browser ist von deinem Konto abgemeldet.",
            ),
            Some((&account_url(svc, None), "Sign in again", "Wieder anmelden")),
        ),
    );
    clear_session(svc, &mut r);
    r
}

async fn sign_out_everywhere(
    State(svc): Svc,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    act(svc, headers, form, |svc, h, _, s, _| {
        svc.sign_out_everywhere(&s.account);
        signed_out(svc, lang(h))
    })
    .await
}

async fn end_row(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, _, form, s, _| {
        let id = get_field(form, "id").unwrap_or_default();
        if svc.end_row(&s.account, id) {
            see_other(&account_url(svc, Some("ended")))
        } else {
            see_other(&format!("{}{}", svc.issuer(), Tab::Security.path()))
        }
    })
    .await
}

/// `POST /account/rider` (the former name form): the rider name alone,
/// like *Save changes* on the Profile page.
pub(crate) async fn rename(
    State(svc): Svc,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let name = get_field(form, "name").unwrap_or_default().to_owned();
        let fields = crate::web::ProfileForm {
            name: Some(&name),
            lang: None,
            portrait: None,
        };
        match svc.web_save_profile(&s.account, &a.display_name, fields, lang(h)) {
            Ok(changed) => see_other(&saved_url(svc, &changed)),
            Err(errors) => {
                let typed = Typed {
                    name: Some(name.clone()),
                    lang: None,
                };
                render(svc, h, Tab::Profile, &s, a, None, errors, typed)
            }
        }
    })
    .await
}

async fn add_provider(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, _, form, s, _| {
        match get_field(form, "provider").and_then(Provider::parse) {
            Some(p) if p != Provider::Password && svc.providers().contains(&p) => {
                start(svc, WebPurpose::Link, Some(p), Some(&s.account))
            }
            _ => see_other(&format!("{}{}", svc.issuer(), Tab::Security.path())),
        }
    })
    .await
}

async fn unlink(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let Some(p) = get_field(form, "provider").and_then(Provider::parse) else {
            return see_other(&format!("{}{}", svc.issuer(), Tab::Security.path()));
        };
        match svc.unlink_account(&s.account, p) {
            Ok(()) => see_other(&account_url(svc, Some("unlinked"))),
            Err(_) => {
                let l = lang(h);
                render(
                    svc,
                    h,
                    Tab::Security,
                    &s,
                    a,
                    None,
                    vec![(
                        "signins",
                        t(
                            l,
                            "Your only sign-in cannot be removed: add another one first.",
                            "Deine einzige Anmeldung kann nicht entfernt werden: Füge zuerst eine weitere hinzu.",
                        )
                        .to_owned(),
                    )],
                    Typed::default(),
                )
            }
        }
    })
    .await
}

async fn add_email(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let l = lang(h);
        if !svc.email_accounts() {
            return see_other(&account_url(svc, None));
        }
        let email = get_field(form, "email").unwrap_or_default();
        let pw = get_field(form, "password").unwrap_or_default();
        match svc.add_password_to(&s.account, email, pw, l) {
            Ok(()) => see_other(&account_url(svc, Some("added"))),
            Err((_, e)) => {
                let why = match e.error.as_str() {
                    "conflict" => t(
                        l,
                        "Your account has an e-mail sign-in already.",
                        "Dein Konto hat schon eine E-Mail-Anmeldung.",
                    )
                    .to_owned(),
                    _ if e.error_description.as_deref() == Some("not an e-mail address") => t(
                        l,
                        "Enter your e-mail address (name@example.org).",
                        "Gib deine E-Mail-Adresse ein (name@example.org).",
                    )
                    .to_owned(),
                    _ => e.error_description.unwrap_or(e.error),
                };
                render(
                    svc,
                    h,
                    Tab::Security,
                    &s,
                    a,
                    None,
                    vec![("add", why)],
                    Typed::default(),
                )
            }
        }
    })
    .await
}

async fn change_password(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let l = lang(h);
        let current = get_field(form, "current").unwrap_or_default();
        let new = get_field(form, "password").unwrap_or_default();
        match svc.change_password(&s.account, &s.hash, current, new) {
            Ok(()) => see_other(&account_url(svc, Some("password"))),
            Err(e) => {
                let why = match e.as_str() {
                    "current" => t(
                        l,
                        "The current password is wrong. After several wrong tries, wait a little before the next one.",
                        "Das aktuelle Passwort ist falsch. Nach mehreren Fehlversuchen warte kurz vor dem nächsten.",
                    )
                    .to_owned(),
                    "account" | "storage" => t(l, "Something went wrong. Try again later.", "Etwas ist schiefgegangen. Versuche es später noch einmal.").to_owned(),
                    other => other.to_owned(),
                };
                render(svc, h, Tab::Security, &s, a, None, vec![("password", why)], Typed::default())
            }
        }
    })
    .await
}

async fn change_email(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let l = lang(h);
        let email = get_field(form, "email").unwrap_or_default();
        let current = get_field(form, "current").unwrap_or_default();
        match svc.change_email(&s.account, email, current, l) {
            Ok(_) => see_other(&account_url(svc, Some("email"))),
            Err(code) => {
                let why = match code {
                    "email" => t(l, "Enter the new e-mail address (name@example.org).", "Gib die neue E-Mail-Adresse ein (name@example.org)."),
                    "same" => t(l, "This is your address already.", "Das ist schon deine Adresse."),
                    "password" => t(
                        l,
                        "The current password is wrong. After several wrong tries, wait a little before the next one.",
                        "Das aktuelle Passwort ist falsch. Nach mehreren Fehlversuchen warte kurz vor dem nächsten.",
                    ),
                    _ => t(l, "Something went wrong. Try again later.", "Etwas ist schiefgegangen. Versuche es später noch einmal."),
                };
                render(svc, h, Tab::Security, &s, a, None, vec![("email", why.to_owned())], Typed::default())
            }
        }
    })
    .await
}

/// `POST /account/language` (the former language form): lands on the
/// Profile page.
async fn language(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, _, form, s, _| {
        if let Some(l) = get_field(form, "lang").filter(|l| ["en", "de"].contains(l)) {
            svc.set_mail_lang(&s.account, Lang::parse(l));
        }
        see_other(&account_url(svc, Some("language")))
    })
    .await
}

/// `POST /account/export`: the JSON file (never a hash, token or secret).
pub(crate) async fn export_download(
    State(svc): Svc,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    act(svc, headers, form, |svc, _, _, s, _| {
        match svc.export_account(&s.account) {
            Ok(v) => {
                let mut r = no_store(axum::Json(v).into_response());
                r.headers_mut().insert(
                    header::CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"ocw-account.json\""),
                );
                r.headers_mut().insert(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                );
                r
            }
            Err(_) => internal(),
        }
    })
    .await
}

fn delete_form(
    svc: &AuthService,
    headers: &HeaderMap,
    s: &WebSession,
    a: &crate::store::Account,
    error: Option<&str>,
) -> Response {
    let csrf = form_csrf(svc, headers);
    let recent = svc.now() - s.auth_time <= svc.config().tokens.recent_auth_s;
    let has_password = a
        .identities
        .iter()
        .any(|i| i.provider == Provider::Password);
    with_csrf(
        svc,
        &csrf,
        html(
            if error.is_some() {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            },
            account_page::delete(
                &shell(svc, headers, &csrf, &a.display_name),
                recent,
                has_password,
                error,
            ),
        ),
    )
}

async fn delete_page(State(svc): Svc, headers: HeaderMap) -> Response {
    let s2 = svc.clone();
    blocking(move || match session_of(&s2, &headers) {
        Some((s, a)) => delete_form(&s2, &headers, &s, &a, None),
        None => start(&s2, WebPurpose::SignIn, None, None),
    })
    .await
    .unwrap_or_else(internal)
}

async fn delete(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    act(svc, headers, form, |svc, h, form, s, a| {
        let l = lang(h);
        let confirmed = get_field(form, "confirm") == Some("yes");
        match svc.web_delete(&s, confirmed, get_field(form, "password")) {
            Ok(()) => {
                let mut r = html(
                    StatusCode::OK,
                    account_page::note(
                        l,
                        ("Your account is deleted", "Dein Konto ist gelöscht"),
                        (
                            "Your account and everything kept with it are deleted. Thank you for riding with us – you can always ride without an account.",
                            "Dein Konto und alles, was dazu gespeichert war, sind gelöscht. Danke, dass du mit uns gefahren bist – du kannst jederzeit ohne Konto fahren.",
                        ),
                        None,
                    ),
                );
                clear_session(svc, &mut r);
                r
            }
            Err(e) => {
                let why = match e {
                    DeleteFail::SignInAgain => t(l, "Your last sign-in is more than 15 minutes old: give your password, or sign in again.", "Deine letzte Anmeldung ist älter als 15 Minuten: Gib dein Passwort ein oder melde dich neu an."),
                    DeleteFail::WrongPassword => t(l, "The password is wrong.", "Das Passwort ist falsch."),
                    DeleteFail::NotConfirmed => t(l, "Tick the box to confirm.", "Setze das Häkchen zur Bestätigung."),
                    DeleteFail::Storage => t(l, "Something went wrong. Try again later.", "Etwas ist schiefgegangen. Versuche es später noch einmal."),
                };
                delete_form(svc, h, &s, &a, Some(why))
            }
        }
    })
    .await
}

/// `POST /authorize/continue`: an app's sign-in with the browser's web
/// session ("Continue as …").
async fn continue_as(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    let s2 = svc.clone();
    blocking(move || {
        let svc = s2;
        if !csrf_ok(
            &svc,
            &headers,
            form_cookie_name(&svc),
            get_field(&form, "csrf"),
        ) {
            return expired(lang(&headers), &svc);
        }
        let req = get_field(&form, "req").unwrap_or_default();
        match session_of(&svc, &headers)
            .and_then(|(s, _)| svc.continue_as(req, &s.account, s.auth_time))
        {
            Some(c) => callback_response(c),
            None => html(
                StatusCode::OK,
                crate::pages::message(
                    "Sign in from the app",
                    "This sign-in has expired. Start it again from the app.",
                ),
            ),
        }
    })
    .await
    .unwrap_or_else(internal)
}

fn req_param(q: Option<&str>) -> Option<String> {
    q.and_then(|q| {
        form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "req")
            .map(|(_, v)| v.into_owned())
    })
    .filter(|r| !r.is_empty())
}

/// `GET /create[?req=…]`: *Create an account* – *Use e-mail* or *Use
/// Google* (the user's decision of 2026-12-01), for the sign-in in
/// progress (an app's, a device's, the website's) or, from the home page,
/// for the website.
async fn create_page(State(svc): Svc, RawQuery(q): RawQuery) -> Response {
    let req = req_param(q.as_deref()).filter(|r| svc.form_client(r).is_some());
    let back = match &req {
        Some(r) => format!(
            "{}/login?{}",
            svc.issuer(),
            ocw_auth::client::form(&[("req", r)])
        ),
        None => account_url(&svc, None),
    };
    let google = svc.providers().contains(&Provider::Google);
    html(
        StatusCode::OK,
        crate::pages::create_choice(svc.issuer(), req.as_deref(), google, Some(&back)),
    )
}

/// `GET /create/google[?req=…]`: Google's sign-in for that sign-in (it
/// makes the account the first time); without one, the website's.
async fn create_google(State(svc): Svc, RawQuery(q): RawQuery) -> Response {
    let s2 = svc.clone();
    blocking(move || {
        let svc = s2;
        match req_param(q.as_deref()) {
            None => start(&svc, WebPurpose::SignIn, Some(Provider::Google), None),
            Some(r) => match svc.provider_for_form(&r, Provider::Google) {
                Some(Ok(url)) => see_other(&url),
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "Google sign-in failed to start");
                    html(
                        StatusCode::BAD_GATEWAY,
                        crate::pages::message(
                            "Google is not reachable",
                            "Google's sign-in could not be started. Try again in a minute.",
                        ),
                    )
                }
                None => html(
                    StatusCode::OK,
                    crate::pages::message(
                        "Sign in from the app",
                        "This sign-in has expired. Start it again from the app.",
                    ),
                ),
            },
        }
    })
    .await
    .unwrap_or_else(internal)
}

/// After a sign-up's confirmation (9.2 H6): this browser gets a web
/// session for the new account – from the website's sign-in (`auth_time`)
/// straight to the account page, from the home page's sign-up the "ready"
/// page with the way to it.
pub(crate) async fn signed_up(
    svc: Arc<AuthService>,
    headers: HeaderMap,
    account: String,
    auth_time: Option<i64>,
    ready: Option<String>,
) -> Response {
    blocking(move || {
        let l = lang(&headers);
        let label = browser_label(headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()));
        let id = svc.new_web_session(&account, auth_time.unwrap_or_else(|| svc.now()), &label);
        let mut r = match ready {
            None => see_other(&account_url(&svc, Some("welcome"))),
            Some(name) => html(
                StatusCode::OK,
                account_page::note(
                    l,
                    ("Your account is ready", "Dein Konto ist bereit"),
                    (
                        &format!("Welcome, {name}! Sign in with your e-mail address and password in the app or the browser app – this browser is signed in already."),
                        &format!("Willkommen, {name}! Melde dich in der App oder der Browser-App mit deiner E-Mail-Adresse und deinem Passwort an – dieser Browser ist schon angemeldet."),
                    ),
                    Some((&account_url(&svc, None), "Go to your account", "Zu deinem Konto")),
                ),
            ),
        };
        if let Some(id) = id {
            set_cookie(&mut r, session_cookie(&svc, &id));
        }
        r
    })
    .await
    .unwrap_or_else(internal)
}
