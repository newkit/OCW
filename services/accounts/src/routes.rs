//! The HTTP side (axum): routes onto [`AuthService`].
//!
//! Security on the wire (RFC 9700, RFC 8252, RFC 8628 §5): every answer
//! with a token is `no-store`; pages are never framed or cached and send
//! a referrer only to themselves (`same-origin`); every form checks a CSRF
//! token (a `SameSite=Strict` cookie against the form field; a mailed
//! link's page a field bound to the link) and that the browser sent it
//! from our page (`Origin`, `Sec-Fetch-Site`); the token,
//! device and sign-in endpoints are rate-limited per client address;
//! repeated OAuth parameters are refused; nothing logs a query string, a
//! code or a token.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use ocw_auth::Provider;
use ocw_auth::oidc::ErrorResponse;

use crate::email::{Confirmed, ResetDone, SignIn, SignInForm, Signup, SignupForm};
use crate::email_store::Purpose;
use crate::pages;
use crate::service::{AuthService, Authorize, Callback, OAuthError};
use crate::templates::Lang;
use crate::workshop::{ApiFail, Workshop};
use ocw_account_api::workshop::Endpoint;

type Svc = State<Arc<AuthService>>;
type Pairs = Vec<(String, String)>;

/// The router of every endpoint.
pub fn router(svc: Arc<AuthService>) -> Router {
    Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/authorize", get(authorize))
        .route("/callback/{provider}", get(callback))
        .route("/token", post(token).options(preflight))
        .route("/revoke", post(revoke).options(preflight))
        .route("/device_authorization", post(device_authorization))
        .route("/device", get(device_page))
        .route("/device/confirm", post(device_confirm))
        // E-mail accounts (spec 9.2 H5).
        .route("/device/password", post(device_password))
        .route("/login", get(login_page).post(login))
        .route("/signup", get(signup_page).post(signup))
        .route("/confirm", get(confirm_page).post(confirm))
        .route("/reset", get(reset_page).post(reset))
        .route("/reset/new", get(reset_new_page).post(reset_new))
        .route("/account/password", post(add_password).options(preflight))
        .route("/userinfo", get(userinfo).post(userinfo).options(preflight))
        .route("/account/link", post(link).options(preflight))
        .route(
            "/account/providers/{provider}",
            delete(unlink).options(preflight),
        )
        .route(
            "/account/export",
            get(export)
                .post(crate::account_routes::export_download)
                .options(preflight),
        )
        .route(
            "/account",
            get(crate::account_routes::account_page)
                .delete(delete_account)
                .options(preflight),
        )
        .route(
            "/account/rider",
            get(rider_get)
                .put(rider_put)
                .post(crate::account_routes::rename)
                .options(preflight),
        )
        // The rider's portrait (spec 9.2.1 P4): its state for the apps, the
        // public files, the worker's loopback hand-over.
        .route("/account/portrait", get(portrait_state).options(preflight))
        // The photo wall's thumbnails (spec 14 Phase 4, 4P, Q41): the
        // rider's own, with the token only.
        .route("/account/wall", get(wall_list).options(preflight))
        .route(
            "/account/wall/{id}",
            get(wall_jpeg)
                .put(wall_put)
                .delete(wall_delete)
                .options(preflight),
        )
        .route("/p/{public_id}/{file}", get(portrait_file))
        .route("/internal/portrait/next", get(portrait_next))
        .route("/internal/portrait/{job}", put(portrait_upload))
        .route("/workshop", get(workshop_state).options(preflight))
        .route("/workshop/ledger", get(workshop_ledger).options(preflight))
        .route(
            "/workshop/purchase",
            post(workshop_purchase).options(preflight),
        )
        .route("/workshop/sell", post(workshop_sell).options(preflight))
        .route("/workshop/garage", post(workshop_garage).options(preflight))
        .route("/workshop/repair", post(workshop_repair).options(preflight))
        .route("/rides/credit", post(rides_credit))
        .route("/rides/summary", post(rides_summary).options(preflight))
        .route("/health", get(|| async { "ok" }))
        // The account page and web sessions (spec 9.2 H6).
        .merge(crate::account_routes::routes())
        // A request no route takes still has its body read before the
        // answer (after every route: the 405 fallback reaches only the
        // routes registered before it).
        .fallback(unrouted_404)
        .method_not_allowed_fallback(unrouted_405)
        .with_state(svc)
}

/// The most of an unrouted request's body that is read (and dropped)
/// before its answer: the 2 MiB axum takes by default for a body.
const UNROUTED_DRAIN: usize = 2 * 1024 * 1024;

/// Reads the body of a request no route takes, so its answer is not cut
/// off: axum's own 404 / 405 answer without reading it, hyper then closes
/// the connection over the unread bytes and on Windows the client gets a
/// broken connection (`ConnectionAborted`, os error 10053) instead of the
/// status – the photo wall's `PUT /account/wall/a/b` failed so on
/// Win11Builder (2026-12-06). A larger body is still cut off.
async fn drain(body: axum::body::Body) {
    let _ = axum::body::to_bytes(body, UNROUTED_DRAIN).await;
}

async fn unrouted_404(body: axum::body::Body) -> StatusCode {
    drain(body).await;
    StatusCode::NOT_FOUND
}

async fn unrouted_405(body: axum::body::Body) -> StatusCode {
    drain(body).await;
    StatusCode::METHOD_NOT_ALLOWED
}

/// Serves the router on `listener` until the task is dropped.
pub async fn serve(
    svc: Arc<AuthService>,
    listener: tokio::net::TcpListener,
) -> std::io::Result<()> {
    spawn_mailer(svc.clone());
    axum::serve(
        listener,
        router(svc).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// The mailer (spec 9.2 H4): hands the outbox's mails to the SMTP server
/// whenever one is written and every `mail.poll_s` seconds, and forgets
/// pending sign-ups after 48 hours. Not started without `[mail]` or with
/// `poll_s = 0` (the tests deliver by hand).
pub fn spawn_mailer(svc: Arc<AuthService>) {
    let Some(poll) = svc
        .config()
        .mail
        .as_ref()
        .map(|m| m.poll_s)
        .filter(|&s| s > 0)
    else {
        return;
    };
    tokio::spawn(async move {
        let mut last_purge = 0;
        loop {
            let s = svc.clone();
            let now = svc.now();
            let purge = now - last_purge >= 3600;
            if purge {
                last_purge = now;
            }
            let _ = tokio::task::spawn_blocking(move || {
                s.deliver_mail();
                if purge {
                    s.forget_old_links();
                }
            })
            .await;
            svc.mail_wait(std::time::Duration::from_secs(poll)).await;
        }
    });
}

pub(crate) fn client_ip(svc: &AuthService, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let trusted = svc.config().rate_limit.trusted_proxy.as_deref();
    if trusted.is_some_and(|p| p.parse::<IpAddr>().ok() == Some(peer.ip()))
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|s| s.trim().parse().ok())
    {
        return ip;
    }
    peer.ip()
}

fn too_many() -> Response {
    json_error((
        429,
        ErrorResponse::new("slow_down", "too many requests; wait a minute"),
    ))
}

fn limited(
    svc: &AuthService,
    peer: SocketAddr,
    headers: &HeaderMap,
    endpoint: &'static str,
) -> bool {
    !svc.limiter
        .allow(client_ip(svc, peer, headers), endpoint, svc.now())
}

/// OAuth parameters must not repeat (RFC 6749 §3.1).
fn has_duplicates(pairs: &Pairs) -> bool {
    let mut keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    keys.sort_unstable();
    keys.windows(2).any(|w| w[0] == w[1])
}

pub(crate) fn no_store(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    r
}

fn json_ok<T: serde::Serialize>(v: &T) -> Response {
    no_store(axum::Json(v).into_response())
}

fn json_error((status, body): OAuthError) -> Response {
    let mut r = no_store(
        (
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            axum::Json(body),
        )
            .into_response(),
    );
    if status == 401 {
        r.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    r
}

pub(crate) fn html(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // `same-origin`, not `no-referrer`: no other site sees our URLs (a
    // mailed link's token), and the browser still sends our `Origin` with
    // the pages' forms – under `no-referrer` it sends `Origin: null`, and
    // every form was refused as "expired" (the live bug of 2026-11-30).
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            // `img-src 'self'`: the rider's portrait on the account page,
            // served by this service on the same origin (spec 9.2.1 P4).
            // `font-src 'self'`: the headings' fonts from the site's own
            // /fonts/ (spec 3.2.7 *Brand font*), never from elsewhere.
            "default-src 'none'; img-src 'self'; font-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    );
    r
}

pub(crate) fn redirect(url: &str) -> Response {
    match HeaderValue::from_str(url) {
        Ok(v) => {
            let mut r = StatusCode::FOUND.into_response();
            r.headers_mut().insert(header::LOCATION, v);
            r.headers_mut().insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            no_store(r)
        }
        Err(_) => html(
            StatusCode::BAD_REQUEST,
            pages::message("Sign-in failed", "Bad redirect."),
        ),
    }
}

/// CORS for the browser app's calls (allowed origins of the clients).
fn cors(svc: &AuthService, headers: &HeaderMap, mut r: Response) -> Response {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok())
        && svc.cors_origin_allowed(origin)
        && let Ok(v) = HeaderValue::from_str(origin)
    {
        let h = r.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
        h.insert(header::VARY, HeaderValue::from_static("Origin"));
        // The rider's revision (spec 9.2.1 P3).
        h.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("ETag"),
        );
    }
    r
}

async fn preflight(State(svc): Svc, headers: HeaderMap) -> Response {
    let mut r = StatusCode::NO_CONTENT.into_response();
    let h = r.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, DELETE"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type, idempotency-key, if-match"),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    cors(&svc, &headers, r)
}

/// Discovery, also for the browser app's page (CORS for the clients'
/// origins: the page asks which providers to offer, spec 9.2 H3).
async fn discovery(State(svc): Svc, headers: HeaderMap) -> Response {
    let r = axum::Json(svc.discovery()).into_response();
    cors(&svc, &headers, r)
}

async fn jwks(State(svc): Svc) -> Response {
    let mut r = axum::Json(svc.jwks()).into_response();
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    r
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

async fn authorize(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<Pairs>,
) -> Response {
    if limited(&svc, peer, &headers, "authorize") {
        return html(
            StatusCode::TOO_MANY_REQUESTS,
            pages::message("Slow down", "Too many sign-ins from here; wait a minute."),
        );
    }
    if has_duplicates(&q) {
        return html(
            StatusCode::BAD_REQUEST,
            pages::message("Sign-in failed", "Repeated parameters."),
        );
    }
    let s = svc.clone();
    let session = cookie(&headers, svc.session_cookie_name());
    // The browser's web session (9.2 H6): its rider name for "Continue as …".
    let signed_in = |s: Arc<AuthService>| async move {
        blocking(move || {
            s.web_session(session.as_deref())
                .map(|(_, a)| a.display_name)
        })
        .await
        .flatten()
    };
    match blocking(move || s.authorize(&q)).await {
        Some(Authorize::Choose {
            client,
            links,
            form,
            req,
            fresh,
        }) => {
            let csrf = form_csrf(&svc, &headers);
            let name = if fresh {
                None
            } else {
                signed_in(svc.clone()).await
            };
            let cont = name.map(|name| pages::ContinueAs {
                base: svc.issuer().to_owned(),
                req,
                csrf: csrf.clone(),
                name,
            });
            let f = form.map(|req| email_form(&svc, req, &csrf));
            with_csrf(
                &svc,
                &csrf,
                html(
                    StatusCode::OK,
                    pages::choose(
                        &client,
                        &links,
                        &svc.unavailable_providers(),
                        f.as_ref(),
                        cont.as_ref(),
                    ),
                ),
            )
        }
        Some(Authorize::Password {
            client,
            form,
            fresh,
        }) => {
            let csrf = form_csrf(&svc, &headers);
            let name = if fresh {
                None
            } else {
                signed_in(svc.clone()).await
            };
            let cont = name.map(|name| pages::ContinueAs {
                base: svc.issuer().to_owned(),
                req: form.clone(),
                csrf: csrf.clone(),
                name,
            });
            let f = email_form(&svc, form, &csrf);
            with_csrf(
                &svc,
                &csrf,
                html(
                    StatusCode::OK,
                    pages::password_sign_in(&client, &f, cont.as_ref()),
                ),
            )
        }
        Some(Authorize::Redirect(url)) => redirect(&url),
        Some(Authorize::Page(text)) => html(
            StatusCode::BAD_REQUEST,
            pages::message("Sign-in failed", &text),
        ),
        None => html(
            StatusCode::INTERNAL_SERVER_ERROR,
            pages::message("Sign-in failed", "Internal error."),
        ),
    }
}

async fn callback(
    State(svc): Svc,
    Path(provider): Path<String>,
    Query(q): Query<Pairs>,
) -> Response {
    let Some(provider) = Provider::parse(&provider).filter(|p| *p != Provider::Password) else {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "Unknown provider."),
        );
    };
    let s = svc.clone();
    match blocking(move || s.callback(provider, &q)).await {
        Some(Callback::Redirect(url)) => redirect(&url),
        Some(Callback::Page { title, text }) => html(StatusCode::OK, pages::message(&title, &text)),
        None => html(
            StatusCode::INTERNAL_SERVER_ERROR,
            pages::message("Sign-in failed", "Internal error."),
        ),
    }
}

async fn token(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    let r = if limited(&svc, peer, &headers, "token") {
        too_many()
    } else if has_duplicates(&form) {
        json_error((
            400,
            ErrorResponse::new("invalid_request", "repeated parameters"),
        ))
    } else {
        match svc.token(&form) {
            Ok(t) => json_ok(&t),
            Err(e) => json_error(e),
        }
    };
    cors(&svc, &headers, r)
}

async fn revoke(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    svc.revoke(&form);
    cors(&svc, &headers, no_store(StatusCode::OK.into_response()))
}

async fn device_authorization(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    if limited(&svc, peer, &headers, "device") {
        return too_many();
    }
    match svc.device_authorization(&form) {
        Ok(d) => json_ok(&d),
        Err(e) => json_error(e),
    }
}

fn csrf_cookie_name(svc: &AuthService) -> &'static str {
    if svc.issuer().starts_with("https://") {
        "__Host-ocw_device_csrf"
    } else {
        "ocw_device_csrf"
    }
}

pub(crate) fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_owned())
}

pub(crate) fn origin_of(url: &str) -> &str {
    let after = url.find("://").map_or(0, |i| i + 3);
    match url[after..].find('/') {
        Some(i) => &url[..after + i],
        None => url,
    }
}

async fn device_page(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<Pairs>,
) -> Response {
    let code = q
        .iter()
        .find(|(k, _)| k == "user_code")
        .map(|(_, v)| v.clone());
    let Some(code) = code else {
        return html(StatusCode::OK, pages::device_enter(svc.issuer(), None));
    };
    if limited(&svc, peer, &headers, "device-page") {
        return html(
            StatusCode::TOO_MANY_REQUESTS,
            pages::device_enter(svc.issuer(), Some("Too many tries; wait a minute.")),
        );
    }
    let (Some(normal), Some(client)) = (
        AuthService::normalize_user_code(&code),
        svc.device_lookup(&code),
    ) else {
        return html(
            StatusCode::OK,
            pages::device_enter(svc.issuer(), Some("This code is unknown or has expired.")),
        );
    };
    let csrf = crate::random_token();
    // The device's sign-in for *No account? Create one* (9.2 H6).
    let dreq = svc
        .email_accounts()
        .then(|| svc.device_form(&normal))
        .flatten();
    let mut r = html(
        StatusCode::OK,
        pages::device_confirm(
            svc.issuer(),
            &client,
            &normal,
            &csrf,
            &svc.providers(),
            dreq.as_deref(),
            None,
        ),
    );
    let secure = if svc.issuer().starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}={csrf}; Path=/; HttpOnly; SameSite=Strict; Max-Age=900{secure}",
        csrf_cookie_name(&svc)
    )) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

async fn device_confirm(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if limited(&svc, peer, &headers, "device-page") {
        return html(
            StatusCode::TOO_MANY_REQUESTS,
            pages::device_enter(svc.issuer(), Some("Too many tries; wait a minute.")),
        );
    }
    // CSRF: the form's token must be the cookie's (SameSite=Strict), and
    // a browser's Origin must be ours.
    if !csrf_ok(&svc, &headers, csrf_cookie_name(&svc), get("csrf")) {
        return html(
            StatusCode::FORBIDDEN,
            pages::message(
                "Not confirmed",
                "The page expired. Open the device link again.",
            ),
        );
    }
    let code = get("user_code").unwrap_or_default().to_owned();
    match get("action") {
        Some("deny") => {
            svc.device_deny(&code);
            html(
                StatusCode::OK,
                pages::message("Cancelled", "The device was not signed in."),
            )
        }
        Some(p) => {
            let Some(provider) = Provider::parse(p) else {
                return html(
                    StatusCode::BAD_REQUEST,
                    pages::message("Not confirmed", "Unknown provider."),
                );
            };
            let s = svc.clone();
            match blocking(move || s.device_start(&code, provider)).await {
                Some(Ok(url)) => {
                    let mut r = redirect(&url);
                    *r.status_mut() = StatusCode::SEE_OTHER;
                    r
                }
                Some(Err(e)) => html(StatusCode::OK, pages::device_enter(svc.issuer(), Some(&e))),
                None => html(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    pages::message("Sign-in failed", "Internal error."),
                ),
            }
        }
        None => html(
            StatusCode::BAD_REQUEST,
            pages::message("Not confirmed", "No choice made."),
        ),
    }
}

/// A form sent from one of our pages, as the browser tells: its `Origin`
/// is ours – or `null` together with `Sec-Fetch-Site: same-origin` (a
/// page served with `Referrer-Policy: no-referrer` gets `Origin: null` on
/// its forms; ours were until 2026-11-30, and a tab may still hold one) –
/// and its `Sec-Fetch-Site`, when sent, `same-origin`. A client that is no
/// browser sends neither and passes (it carries nobody's cookies).
fn same_origin(svc: &AuthService, headers: &HeaderMap) -> bool {
    let get = |h: &str| headers.get(h).and_then(|v| v.to_str().ok());
    let site = get("sec-fetch-site");
    if site.is_some_and(|s| s != "same-origin") {
        return false;
    }
    match get(header::ORIGIN.as_str()) {
        None => true,
        Some("null") => site == Some("same-origin"),
        Some(o) => o == origin_of(svc.issuer()),
    }
}

/// The form's token must be the cookie's (`SameSite=Strict`) and the
/// request [`same_origin`].
pub(crate) fn csrf_ok(
    svc: &AuthService,
    headers: &HeaderMap,
    cookie_name: &str,
    field: Option<&str>,
) -> bool {
    if !same_origin(svc, headers) {
        tracing::info!("a form from another site (Origin / Sec-Fetch-Site): refused");
        return false;
    }
    match (cookie(headers, cookie_name), field) {
        (Some(c), Some(f)) if !c.is_empty() && ocw_auth::constant_time_eq(&c, f) => true,
        (None, _) => {
            tracing::info!("a form without its CSRF cookie: refused");
            false
        }
        _ => {
            tracing::info!("a form whose CSRF field is not its cookie's: refused");
            false
        }
    }
}

/// The button of a mailed link's page (the confirmation, the new
/// password): sent from our page ([`same_origin`]) with the field bound to
/// the link ([`AuthService::link_form_token`]) – no cookie, no form time.
fn link_form_ok(svc: &AuthService, headers: &HeaderMap, token: &str, field: Option<&str>) -> bool {
    if !same_origin(svc, headers) {
        tracing::info!("a mailed link's form from another site: refused");
        return false;
    }
    field.is_some_and(|f| svc.link_form_ok(token, f))
}

// ---- e-mail accounts (spec 9.2 H5) --------------------------------------

pub(crate) fn form_cookie_name(svc: &AuthService) -> &'static str {
    if svc.issuer().starts_with("https://") {
        "__Host-ocw_form_csrf"
    } else {
        "ocw_form_csrf"
    }
}

/// The e-mail forms' CSRF token: the browser's cookie when it has one
/// (several tabs), else a new one.
pub(crate) fn form_csrf(svc: &AuthService, headers: &HeaderMap) -> String {
    cookie(headers, form_cookie_name(svc))
        .filter(|c| {
            (32..=64).contains(&c.len())
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .unwrap_or_else(crate::random_token)
}

pub(crate) fn with_csrf(svc: &AuthService, csrf: &str, mut r: Response) -> Response {
    let secure = if svc.issuer().starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}={csrf}; Path=/; HttpOnly; SameSite=Strict; Max-Age=3600{secure}",
        form_cookie_name(svc)
    )) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

fn email_form(svc: &AuthService, req: String, csrf: &str) -> pages::EmailForm {
    pages::EmailForm {
        base: svc.issuer().to_owned(),
        req,
        csrf: csrf.to_owned(),
        stamp: svc.form_stamp(),
        email: String::new(),
        error: None,
    }
}

pub(crate) fn lang(headers: &HeaderMap) -> Lang {
    Lang::from_accept(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok()),
    )
}

pub(crate) fn field(form: &Pairs, k: &str) -> String {
    form.iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

pub(crate) fn expired_form() -> Response {
    html(
        StatusCode::FORBIDDEN,
        pages::message(
            "The page expired",
            "This form is too old (or was sent too fast). Go back, reload the page and try again.",
        ),
    )
}

pub(crate) fn slow_down() -> Response {
    html(
        StatusCode::TOO_MANY_REQUESTS,
        pages::message(
            "Slow down",
            "Too many tries from here. Wait a while and try again.",
        ),
    )
}

pub(crate) fn internal() -> Response {
    html(
        StatusCode::INTERNAL_SERVER_ERROR,
        pages::message("Something went wrong", "Internal error. Try again later."),
    )
}

/// The end of a sign-in: back to the app, or the device's page.
pub(crate) fn callback_response(c: Callback) -> Response {
    match c {
        Callback::Redirect(url) => {
            let mut r = redirect(&url);
            *r.status_mut() = StatusCode::SEE_OTHER;
            r
        }
        Callback::Page { title, text } => html(StatusCode::OK, pages::message(&title, &text)),
    }
}

/// `GET /login?req=…`: the e-mail sign-in of an app's sign-in (the
/// sign-up page's "I have an account").
async fn login_page(State(svc): Svc, headers: HeaderMap, Query(q): Query<Pairs>) -> Response {
    let req = field(&q, "req");
    match svc.form_client(&req) {
        Some(client) if svc.email_accounts() => {
            let csrf = form_csrf(&svc, &headers);
            let f = email_form(&svc, req, &csrf);
            with_csrf(
                &svc,
                &csrf,
                html(StatusCode::OK, pages::password_sign_in(&client, &f, None)),
            )
        }
        _ => html(
            StatusCode::OK,
            pages::message(
                "Sign in from the app",
                "This sign-in has expired. Start it again from the app.",
            ),
        ),
    }
}

/// `POST /login`: the e-mail form of the sign-in page.
async fn login(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    if !svc.email_accounts() {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "No e-mail accounts here."),
        );
    }
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !csrf_ok(&svc, &headers, form_cookie_name(&svc), fv("csrf")) {
        return expired_form();
    }
    let f = SignInForm {
        req: field(&form, "req"),
        email: field(&form, "email"),
        password: field(&form, "password"),
        stamp: field(&form, "t"),
        honeypot: field(&form, crate::email::HONEYPOT),
    };
    let ip = client_ip(&svc, peer, &headers);
    let s = svc.clone();
    let f2 = f.clone();
    match blocking(move || s.password_sign_in(&f2, ip)).await {
        Some(SignIn::Done(c)) => callback_response(c),
        Some(SignIn::Failed) => {
            let client = svc.form_client(&f.req).unwrap_or_default();
            let csrf = form_csrf(&svc, &headers);
            let mut ef = email_form(&svc, f.req, &csrf);
            ef.email = f.email;
            ef.error = Some(crate::email::SIGN_IN_FAILED.into());
            with_csrf(
                &svc,
                &csrf,
                html(
                    StatusCode::UNAUTHORIZED,
                    pages::password_sign_in(&client, &ef, None),
                ),
            )
        }
        Some(SignIn::Expired) => expired_form(),
        Some(SignIn::Slow) => slow_down(),
        None => internal(),
    }
}

/// `POST /device/password`: the device page's e-mail form.
async fn device_password(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !svc.email_accounts() {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "No e-mail accounts here."),
        );
    }
    if !csrf_ok(&svc, &headers, csrf_cookie_name(&svc), fv("csrf")) {
        return html(
            StatusCode::FORBIDDEN,
            pages::message(
                "Not confirmed",
                "The page expired. Open the device link again.",
            ),
        );
    }
    let code = field(&form, "user_code");
    let (email, password) = (field(&form, "email"), field(&form, "password"));
    let ip = client_ip(&svc, peer, &headers);
    let s = svc.clone();
    let c = code.clone();
    match blocking(move || s.device_password(&c, &email, &password, ip)).await {
        Some(SignIn::Done(c)) => callback_response(c),
        Some(SignIn::Failed) => {
            let client = svc.device_lookup(&code).unwrap_or_default();
            let normal = AuthService::normalize_user_code(&code).unwrap_or_default();
            let dreq = svc.device_form(&normal).unwrap_or_default();
            html(
                StatusCode::UNAUTHORIZED,
                pages::device_confirm(
                    svc.issuer(),
                    &client,
                    &normal,
                    fv("csrf").unwrap_or_default(),
                    &svc.providers(),
                    Some(&dreq),
                    Some(crate::email::SIGN_IN_FAILED),
                ),
            )
        }
        Some(SignIn::Expired) => html(
            StatusCode::OK,
            pages::device_enter(svc.issuer(), Some("This code is unknown or has expired.")),
        ),
        Some(SignIn::Slow) => slow_down(),
        None => internal(),
    }
}

fn signup_form(svc: &AuthService, req: Option<String>, csrf: &str) -> pages::SignupPage {
    pages::SignupPage {
        base: svc.issuer().to_owned(),
        req,
        csrf: csrf.to_owned(),
        stamp: svc.form_stamp(),
        privacy: format!("{}/privacy", origin_of(svc.issuer())),
        ..pages::SignupPage::default()
    }
}

/// `GET /signup[?req=…]`: the sign-up form (from an app's sign-in, or the
/// home page's *Create an account*).
async fn signup_page(State(svc): Svc, headers: HeaderMap, Query(q): Query<Pairs>) -> Response {
    if !svc.email_accounts() {
        return html(
            StatusCode::OK,
            pages::message(
                "Not available yet",
                "Accounts with an e-mail address are not available here yet.",
            ),
        );
    }
    let req = Some(field(&q, "req")).filter(|r| svc.form_client(r).is_some());
    let csrf = form_csrf(&svc, &headers);
    let p = signup_form(&svc, req, &csrf);
    with_csrf(&svc, &csrf, html(StatusCode::OK, pages::signup(&p)))
}

/// `POST /signup`.
async fn signup(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    if !svc.email_accounts() {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "No e-mail accounts here."),
        );
    }
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !csrf_ok(&svc, &headers, form_cookie_name(&svc), fv("csrf")) {
        return expired_form();
    }
    let f = SignupForm {
        req: fv("req").filter(|r| !r.is_empty()).map(str::to_owned),
        email: field(&form, "email"),
        password: field(&form, "password"),
        name: field(&form, "name"),
        age: fv("age").is_some(),
        stamp: field(&form, "t"),
        honeypot: field(&form, crate::email::HONEYPOT),
    };
    let ip = client_ip(&svc, peer, &headers);
    let lang = lang(&headers);
    let s = svc.clone();
    let f2 = f.clone();
    match blocking(move || s.signup(&f2, ip, lang)).await {
        Some(Signup::Sent { email }) => html(StatusCode::OK, pages::signup_sent(&email)),
        Some(Signup::Invalid(errors)) => {
            let csrf = form_csrf(&svc, &headers);
            let mut p = signup_form(&svc, f.req, &csrf);
            p.email = f.email;
            p.name = f.name;
            p.errors = errors;
            with_csrf(
                &svc,
                &csrf,
                html(StatusCode::UNPROCESSABLE_ENTITY, pages::signup(&p)),
            )
        }
        Some(Signup::Expired) => expired_form(),
        Some(Signup::Slow) => slow_down(),
        None => internal(),
    }
}

fn link_expired() -> Response {
    html(
        StatusCode::OK,
        pages::message(
            "This link has expired",
            "The link was already used or is too old. Sign up again, or ask for a new link with \"Forgot your password?\".",
        ),
    )
}

/// A mailed link's page whose form does not match: another site's form,
/// or a page shown before the service restarted.
fn link_page_stale() -> Response {
    html(
        StatusCode::FORBIDDEN,
        pages::message(
            "Open the link again",
            "This page could not be checked. Open the link in the mail again and press the button.",
        ),
    )
}

fn confirm_link_valid(svc: &AuthService, token: &str) -> bool {
    svc.link_valid(token, Purpose::Confirm) || svc.link_valid(token, Purpose::Link)
}

/// `GET /confirm?token=…`: the button that confirms (opening the link uses
/// nothing). Opened from a webmail – another site – so its form carries
/// no cookie and no form time, only a field bound to the link.
async fn confirm_page(State(svc): Svc, Query(q): Query<Pairs>) -> Response {
    let token = field(&q, "token");
    if !confirm_link_valid(&svc, &token) {
        return link_expired();
    }
    let csrf = svc.link_form_token(&token);
    html(StatusCode::OK, pages::confirm(svc.issuer(), &token, &csrf))
}

/// `POST /confirm`: the account made (or the address added).
async fn confirm(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    // A used, unknown or old link says so, whatever the form.
    let token = field(&form, "token");
    if !confirm_link_valid(&svc, &token) {
        return link_expired();
    }
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !link_form_ok(&svc, &headers, &token, fv("csrf")) {
        return link_page_stale();
    }
    let s = svc.clone();
    match blocking(move || s.confirm(&token)).await {
        Some(Confirmed::Done(c)) => callback_response(c),
        Some(Confirmed::Ready { name, account }) => {
            crate::account_routes::signed_up(svc, headers, account, None, Some(name)).await
        }
        Some(Confirmed::Website { account, auth_time }) => {
            crate::account_routes::signed_up(svc, headers, account, Some(auth_time), None).await
        }
        Some(Confirmed::Linked) => html(
            StatusCode::OK,
            pages::message(
                "Address confirmed",
                "You can now sign in with this e-mail address and your password too.",
            ),
        ),
        Some(Confirmed::Changed) => html(
            StatusCode::OK,
            pages::message(
                "Address changed",
                "Your account now signs in with this e-mail address and your password. We told the old address.",
            ),
        ),
        Some(Confirmed::Invalid) => link_expired(),
        Some(Confirmed::NameTaken) => html(
            StatusCode::CONFLICT,
            pages::message(
                "The rider name was taken",
                "Another rider took this name in the meantime. Sign up again with another name.",
            ),
        ),
        Some(Confirmed::AddressTaken) => html(
            StatusCode::CONFLICT,
            pages::message(
                "This address has an account",
                "This e-mail address already signs in to an account. Sign in with it, or set a new password with \"Forgot your password?\".",
            ),
        ),
        None => internal(),
    }
}

/// `GET /reset`: *Forgot your password?*
async fn reset_page(State(svc): Svc, headers: HeaderMap) -> Response {
    if !svc.email_accounts() {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "No e-mail accounts here."),
        );
    }
    let csrf = form_csrf(&svc, &headers);
    with_csrf(
        &svc,
        &csrf,
        html(
            StatusCode::OK,
            pages::reset_request(svc.issuer(), &csrf, &svc.form_stamp(), None),
        ),
    )
}

/// `POST /reset`: the same answer for every address.
async fn reset(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    if !svc.email_accounts() {
        return html(
            StatusCode::NOT_FOUND,
            pages::message("Not found", "No e-mail accounts here."),
        );
    }
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !csrf_ok(&svc, &headers, form_cookie_name(&svc), fv("csrf")) {
        return expired_form();
    }
    let (email, stamp, hp) = (
        field(&form, "email"),
        field(&form, "t"),
        field(&form, crate::email::HONEYPOT),
    );
    let ip = client_ip(&svc, peer, &headers);
    let lang = lang(&headers);
    let s = svc.clone();
    match blocking(move || s.reset_request(&email, &stamp, &hp, ip, lang)).await {
        Some(Ok(())) => html(StatusCode::OK, pages::reset_sent()),
        Some(Err(SignIn::Slow)) => slow_down(),
        Some(Err(_)) => expired_form(),
        None => internal(),
    }
}

/// `GET /reset/new?token=…`: the new password's form (opened from a
/// webmail like the confirmation: its field is bound to the link).
async fn reset_new_page(State(svc): Svc, Query(q): Query<Pairs>) -> Response {
    let token = field(&q, "token");
    if !svc.link_valid(&token, Purpose::Reset) {
        return link_expired();
    }
    let csrf = svc.link_form_token(&token);
    html(
        StatusCode::OK,
        pages::reset_new(svc.issuer(), &token, &csrf, None),
    )
}

/// `POST /reset/new`.
async fn reset_new(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<Pairs>,
) -> Response {
    let token = field(&form, "token");
    if !svc.link_valid(&token, Purpose::Reset) {
        return link_expired();
    }
    let fv = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if !link_form_ok(&svc, &headers, &token, fv("csrf")) {
        return link_page_stale();
    }
    if !svc.windows.allow(
        &format!("reset-new:{}", client_ip(&svc, peer, &headers)),
        &[(svc.config().rate_limit.signin_per_minute, 60)],
        svc.now(),
    ) {
        return slow_down();
    }
    let password = field(&form, "password");
    let s = svc.clone();
    let t = token.clone();
    match blocking(move || s.reset_finish(&t, &password)).await {
        Some(ResetDone::Done) => html(
            StatusCode::OK,
            pages::message(
                "Your password is changed",
                "Every app and browser was signed out. Sign in again with your new password.",
            ),
        ),
        Some(ResetDone::Weak(e)) => html(
            StatusCode::UNPROCESSABLE_ENTITY,
            pages::reset_new(svc.issuer(), &token, &svc.link_form_token(&token), Some(&e)),
        ),
        Some(ResetDone::Invalid) => link_expired(),
        None => internal(),
    }
}

/// `POST /account/password` (bearer): add an e-mail sign-in to the
/// account – a link goes to the address (202 in every case).
async fn add_password(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    let a = owned_auth(&headers);
    let lang = lang(&headers);
    let s = svc.clone();
    let r = match blocking(move || s.add_password(a.as_deref(), &form, lang)).await {
        Some(Ok(())) => no_store(
            (
                StatusCode::ACCEPTED,
                axum::Json(serde_json::json!({ "status": "a link was sent to the address" })),
            )
                .into_response(),
        ),
        Some(Err(e)) => json_error(e),
        None => json_error((500, ErrorResponse::new("server_error", "internal error"))),
    };
    cors(&svc, &headers, r)
}

fn auth_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
}

async fn userinfo(State(svc): Svc, headers: HeaderMap) -> Response {
    let r = match svc.userinfo(auth_header(&headers)) {
        Ok(u) => json_ok(&u),
        Err(e) => json_error(e),
    };
    cors(&svc, &headers, r)
}

async fn link(State(svc): Svc, headers: HeaderMap, Form(form): Form<Pairs>) -> Response {
    let r = match svc.link_ticket(auth_header(&headers), &form) {
        Ok(t) => json_ok(&t),
        Err(e) => json_error(e),
    };
    cors(&svc, &headers, r)
}

async fn unlink(State(svc): Svc, headers: HeaderMap, Path(provider): Path<String>) -> Response {
    let r = match Provider::parse(&provider) {
        None => json_error((404, ErrorResponse::new("not_found", "unknown provider"))),
        Some(p) => match svc.unlink(auth_header(&headers), p) {
            Ok(u) => json_ok(&u),
            Err(e) => json_error(e),
        },
    };
    cors(&svc, &headers, r)
}

async fn export(State(svc): Svc, headers: HeaderMap) -> Response {
    let r = match svc.export(auth_header(&headers)) {
        Ok(v) => {
            let mut r = json_ok(&v);
            r.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"ocw-account.json\""),
            );
            r
        }
        Err(e) => json_error(e),
    };
    cors(&svc, &headers, r)
}

async fn delete_account(State(svc): Svc, headers: HeaderMap) -> Response {
    let r = match svc.delete_account(auth_header(&headers)) {
        Ok(()) => no_store(StatusCode::NO_CONTENT.into_response()),
        Err(e) => json_error(e),
    };
    cors(&svc, &headers, r)
}

// ---- workshop and rides (spec 14 Phase 4, 4O) ---------------------------

fn api<T: serde::Serialize>(r: Option<Result<T, ApiFail>>) -> Response {
    match r {
        Some(Ok(v)) => json_ok(&v),
        Some(Err(e)) => json_error(e.into_oauth()),
        None => json_error((500, ErrorResponse::new("server_error", "internal error"))),
    }
}

fn owned_auth(headers: &HeaderMap) -> Option<String> {
    auth_header(headers).map(str::to_owned)
}

async fn wall_list(State(svc): Svc, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || crate::wall::Wall::new(s).list(a.as_deref())).await;
    cors(&svc, &headers, no_store(api(r)))
}

/// `GET /account/wall/{id}`: the JPEG; `?as=json`: `{"jpeg_b64": …}` (the
/// browser's JSON fetch).
async fn wall_jpeg(
    State(svc): Svc,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || crate::wall::Wall::new(s).jpeg(a.as_deref(), &id)).await;
    let as_json = q.get("as").is_some_and(|v| v == "json");
    let r = match r {
        Some(Ok(bytes)) if as_json => {
            use base64::Engine;
            no_store(api(Some(Ok::<_, crate::workshop::ApiFail>(
                serde_json::json!({
                    "jpeg_b64": base64::engine::general_purpose::STANDARD.encode(&bytes)
                }),
            ))))
        }
        Some(Ok(bytes)) => {
            let mut r = no_store((StatusCode::OK, bytes).into_response());
            r.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            r
        }
        Some(Err(e)) => json_error(e.into_oauth()),
        None => api::<()>(None),
    };
    cors(&svc, &headers, r)
}

async fn wall_put(
    State(svc): Svc,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || crate::wall::Wall::new(s).put(a.as_deref(), &id, &body)).await;
    cors(&svc, &headers, no_store(api(r)))
}

async fn wall_delete(State(svc): Svc, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || crate::wall::Wall::new(s).delete(a.as_deref(), &id)).await;
    cors(&svc, &headers, no_store(api(r)))
}

async fn workshop_state(State(svc): Svc, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || Workshop::new(s).state(a.as_deref())).await;
    cors(&svc, &headers, api(r))
}

async fn workshop_ledger(State(svc): Svc, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || Workshop::new(s).ledger(a.as_deref())).await;
    cors(&svc, &headers, api(r))
}

async fn workshop_action(
    svc: Arc<AuthService>,
    headers: HeaderMap,
    endpoint: Endpoint,
    body: Bytes,
) -> Response {
    let a = owned_auth(&headers);
    let key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let s = svc.clone();
    let r =
        blocking(move || Workshop::new(s).act(a.as_deref(), endpoint, key.as_deref(), &body)).await;
    cors(&svc, &headers, api(r))
}

async fn workshop_purchase(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    workshop_action(svc, headers, Endpoint::Purchase, body).await
}

async fn workshop_sell(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    workshop_action(svc, headers, Endpoint::Sell, body).await
}

async fn workshop_garage(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    workshop_action(svc, headers, Endpoint::Garage, body).await
}

/// The rider with its revision as the `ETag` (spec 9.2.1 P3).
fn rider_answer(d: &ocw_account_api::rider::RiderDoc) -> Response {
    let mut r = json_ok(d);
    if let Ok(v) = HeaderValue::from_str(&ocw_account_api::rider::etag(d.revision)) {
        r.headers_mut().insert(header::ETAG, v);
    }
    r
}

async fn rider_get(State(svc): Svc, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || crate::riders::Riders::new(s).get(a.as_deref())).await;
    let r = match r {
        Some(Ok(d)) => rider_answer(&d),
        other => api(other),
    };
    cors(&svc, &headers, r)
}

/// `PUT /account/rider` with `If-Match` (spec 9.2.1 P3): a stale revision
/// is answered `412` with the account's rider (`Stale`).
async fn rider_put(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    let a = owned_auth(&headers);
    let if_match = headers
        .get(header::IF_MATCH)
        .and_then(|v| v.to_str().ok())
        .and_then(ocw_account_api::rider::parse_if_match);
    let s = svc.clone();
    let r =
        blocking(move || crate::riders::Riders::new(s).put(a.as_deref(), if_match, &body)).await;
    let r = match r {
        Some(Ok(crate::riders::PutAnswer::Kept(d))) => rider_answer(&d),
        Some(Ok(crate::riders::PutAnswer::Stale(current))) => {
            let mut r = no_store(
                (
                    StatusCode::PRECONDITION_FAILED,
                    axum::Json(ocw_account_api::rider::Stale {
                        error: "stale".into(),
                        error_description: "another device saved the rider in between".into(),
                        rider: (*current).clone(),
                    }),
                )
                    .into_response(),
            );
            if let Ok(v) = HeaderValue::from_str(&ocw_account_api::rider::etag(current.revision)) {
                r.headers_mut().insert(header::ETAG, v);
            }
            r
        }
        Some(Err(e)) => api::<()>(Some(Err(e))),
        None => api::<()>(None),
    };
    cors(&svc, &headers, r)
}

async fn workshop_repair(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    workshop_action(svc, headers, Endpoint::Repair, body).await
}

async fn rides_credit(State(svc): Svc, body: Bytes) -> Response {
    let s = svc.clone();
    api(blocking(move || Workshop::new(s).credit(&body)).await)
}

async fn rides_summary(State(svc): Svc, headers: HeaderMap, body: Bytes) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || Workshop::new(s).summary(a.as_deref(), &body)).await;
    cors(&svc, &headers, api(r))
}

/// `GET /account/portrait` (spec 9.2.1 P4): the signed-in rider's
/// portrait – its public id, the URLs of the sizes (rendered PNGs, or the
/// drawing while the render waits), the settings.
async fn portrait_state(State(svc): Svc, headers: HeaderMap) -> Response {
    let a = owned_auth(&headers);
    let s = svc.clone();
    let r = blocking(move || {
        let c = s.bearer(a.as_deref()).map_err(ApiFail::from)?;
        s.portraits()
            .state(&s, &c.sub)
            .ok_or_else(|| ApiFail::new(500, "server_error", "storage error"))
    })
    .await;
    cors(&svc, &headers, api(r))
}

/// `GET /p/<public id>/<hash>-<size>.png|svg`: a portrait's file, cached
/// for a year (a new look is a new name), usable from any origin (the
/// browser app on GitHub Pages): `Cross-Origin-Resource-Policy:
/// cross-origin`, CORS `*`, `nosniff`; an unknown or old name is 404.
async fn portrait_file(
    State(svc): Svc,
    Path((public_id, file)): Path<(String, String)>,
) -> Response {
    let s = svc.clone();
    let f = blocking(move || s.portraits().file(&s, &public_id, &file))
        .await
        .flatten();
    let Some(f) = f else {
        let mut r = (StatusCode::NOT_FOUND, "not found").into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    };
    let mut r = (StatusCode::OK, f.bytes).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(f.content_type),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("cross-origin"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // Opened on its own (the SVG as a document): nothing runs, nothing loads.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    r
}

/// The worker's hand-over is for the machine itself: from the loopback
/// address, never through the proxy (which adds `X-Forwarded-For` – Caddy
/// on the same machine connects from the loopback too), with the worker's
/// token.
fn worker_allowed(svc: &AuthService, peer: SocketAddr, headers: &HeaderMap) -> bool {
    let proxied = [
        "x-forwarded-for",
        "forwarded",
        "x-forwarded-host",
        "x-real-ip",
    ]
    .iter()
    .any(|h| headers.contains_key(*h));
    let bearer = auth_header(headers).and_then(|h| h.strip_prefix("Bearer "));
    peer.ip().is_loopback() && !proxied && svc.portraits().worker_token_ok(bearer)
}

fn worker_refused() -> Response {
    no_store((StatusCode::FORBIDDEN, "forbidden").into_response())
}

/// `GET /internal/portrait/next`: the worker's next job (204: none).
async fn portrait_next(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !worker_allowed(&svc, peer, &headers) {
        return worker_refused();
    }
    let s = svc.clone();
    match blocking(move || s.portraits().next_job(&s)).await.flatten() {
        Some(job) => json_ok(&job),
        None => no_store(StatusCode::NO_CONTENT.into_response()),
    }
}

/// `PUT /internal/portrait/{job}`: the worker's PNGs (checked: type, size,
/// dimensions).
async fn portrait_upload(
    State(svc): Svc,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(job): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !worker_allowed(&svc, peer, &headers) {
        return worker_refused();
    }
    let s = svc.clone();
    let r = blocking(move || s.portraits().upload(&s, &job, &body).map(|()| "kept")).await;
    api(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(origin_of("https://id.example/auth"), "https://id.example");
        assert_eq!(origin_of("http://127.0.0.1:8480"), "http://127.0.0.1:8480");
        let dup: Pairs = vec![("a".into(), "1".into()), ("a".into(), "2".into())];
        assert!(has_duplicates(&dup));
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("x=1; ocw_device_csrf=abc"),
        );
        assert_eq!(cookie(&h, "ocw_device_csrf").as_deref(), Some("abc"));
        assert_eq!(cookie(&h, "y"), None);
    }

    /// Our forms' requests as browsers send them (9.2 H5, the bug of
    /// 2026-11-30: `Origin: null` from a `no-referrer` page).
    #[test]
    fn same_origin_as_the_browser_tells() {
        let svc =
            AuthService::new(crate::config::Config::dev("https://id.example:44433/id")).unwrap();
        let req = |origin: Option<&'static str>, site: Option<&'static str>| {
            let mut h = HeaderMap::new();
            if let Some(o) = origin {
                h.insert(header::ORIGIN, HeaderValue::from_static(o));
            }
            if let Some(s) = site {
                h.insert("sec-fetch-site", HeaderValue::from_static(s));
            }
            same_origin(&svc, &h)
        };
        let ours = Some("https://id.example:44433");
        assert!(req(ours, Some("same-origin")));
        assert!(req(ours, None), "an older browser");
        assert!(req(Some("null"), Some("same-origin")), "a no-referrer page");
        assert!(req(None, None), "no browser");
        assert!(!req(Some("null"), None));
        assert!(!req(Some("null"), Some("cross-site")));
        assert!(!req(Some("https://mail.example.net"), Some("cross-site")));
        assert!(!req(Some("https://mail.example.net"), None));
        assert!(!req(Some("https://id.example"), None), "another port");
        assert!(!req(ours, Some("same-site")));
        assert!(!req(None, Some("cross-site")));
    }
}
