//! Fake providers for development and tests (spec §9.1: no network): an
//! in-process **Google** (OpenID Connect: discovery, authorization with
//! PKCE S256 and nonce, a token endpoint with client authentication, ID
//! tokens signed RS256 like Google's, JWKS) and an in-process **Strava**
//! (OAuth 2: authorization, the token response with the athlete, the
//! rate-limit headers). Both approve every sign-in at once as their
//! configured user, unless told to refuse.
//!
//! [`TestBrowser`] plays the user's browser (follows redirects, keeps
//! cookies, submits forms); [`DevBackend`] wires the fakes and a backend
//! together for `ocw-server --auth-dev`, the screenshots and the browser
//! test. Never used with real providers: the fakes' signing key is a
//! public test key.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use openidconnect::core::{CoreJsonWebKeySet, CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey};
use openidconnect::{JsonWebKeyId, PrivateSigningKey};

use crate::config::{ClientConfig, Config, GoogleConfig, StravaConfig};
use crate::service::AuthService;

/// The fake Google's RSA key (RS256 like Google's ID tokens): made once
/// per process, never stored (no private key in the repository).
fn test_rsa_pem() -> &'static str {
    static PEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PEM.get_or_init(|| {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        let key = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).expect("an RSA key");
        key.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF)
            .expect("PEM encoding")
            .to_string()
    })
}

type Pairs = Vec<(String, String)>;

fn param<'a>(p: &'a Pairs, k: &str) -> Option<&'a str> {
    p.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn found(url: &str) -> Response {
    let mut r = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(url) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{}", ocw_auth::client::form(pairs))
}

async fn spawn(router: Router) -> std::io::Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(format!("http://{addr}"))
}

/// Who the fake signs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeUser {
    pub subject: String,
    pub name: String,
    pub email: String,
}

struct GoogleCode {
    redirect_uri: String,
    challenge: String,
    nonce: String,
    user: FakeUser,
}

struct GoogleState {
    base: String,
    client_id: String,
    client_secret: String,
    key: CoreRsaPrivateSigningKey,
    kid: String,
    user: Mutex<FakeUser>,
    codes: Mutex<HashMap<String, GoogleCode>>,
    deny: AtomicBool,
    wrong_nonce: AtomicBool,
}

/// The fake Google.
#[derive(Clone)]
pub struct FakeGoogle {
    pub base: String,
    state: Arc<GoogleState>,
}

impl FakeGoogle {
    /// Starts it on a free loopback port (inside a Tokio runtime).
    pub async fn start() -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let kid = "fake-google-1".to_owned();
        let key = CoreRsaPrivateSigningKey::from_pem(
            test_rsa_pem(),
            Some(JsonWebKeyId::new(kid.clone())),
        )
        .map_err(std::io::Error::other)?;
        let state = Arc::new(GoogleState {
            base: base.clone(),
            client_id: "fake-google-client.apps.example".into(),
            client_secret: "fake-google-secret".into(),
            key,
            kid,
            user: Mutex::new(FakeUser {
                subject: "108234567890123456789".into(),
                name: "Ada Rider".into(),
                email: "ada@example.org".into(),
            }),
            codes: Mutex::new(HashMap::new()),
            deny: AtomicBool::new(false),
            wrong_nonce: AtomicBool::new(false),
        });
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(g_discovery))
            .route("/authorize", get(g_authorize))
            .route("/token", post(g_token))
            .route("/jwks", get(g_jwks))
            .route("/dev/user", post(g_set_user))
            .with_state(state.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { base, state })
    }

    pub fn config(&self) -> GoogleConfig {
        GoogleConfig {
            client_id: self.state.client_id.clone(),
            client_secret: self.state.client_secret.clone(),
            client_secret_env: None,
            issuer: self.base.clone(),
        }
    }

    pub fn set_user(&self, subject: &str, name: &str, email: &str) {
        *self.state.user.lock().unwrap_or_else(|e| e.into_inner()) = FakeUser {
            subject: subject.into(),
            name: name.into(),
            email: email.into(),
        };
    }

    /// The user cancels at Google.
    pub fn deny(&self, on: bool) {
        self.state.deny.store(on, Ordering::SeqCst);
    }

    /// Issue ID tokens with another nonce (a replayed token).
    pub fn wrong_nonce(&self, on: bool) {
        self.state.wrong_nonce.store(on, Ordering::SeqCst);
    }
}

async fn g_discovery(State(s): State<Arc<GoogleState>>) -> Response {
    axum::Json(serde_json::json!({
        "issuer": s.base,
        "authorization_endpoint": format!("{}/authorize", s.base),
        "token_endpoint": format!("{}/token", s.base),
        "jwks_uri": format!("{}/jwks", s.base),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": ["openid", "email", "profile"],
        "code_challenge_methods_supported": ["S256"],
    }))
    .into_response()
}

/// `POST /dev/user` (form `subject`, `name`, `email`): who the fake
/// Google signs in from now on – the end-to-end tests' second made-up
/// rider (spec 9.2.1 *Launch*: Ada Rider, then Bea Climber). The fake
/// only listens on the loopback address and never runs in production.
async fn g_set_user(State(s): State<Arc<GoogleState>>, Form(f): Form<Pairs>) -> Response {
    let (Some(subject), Some(name), Some(email)) =
        (param(&f, "subject"), param(&f, "name"), param(&f, "email"))
    else {
        return (StatusCode::BAD_REQUEST, "subject, name and email required").into_response();
    };
    *s.user.lock().unwrap_or_else(|e| e.into_inner()) = FakeUser {
        subject: subject.into(),
        name: name.into(),
        email: email.into(),
    };
    StatusCode::NO_CONTENT.into_response()
}

async fn g_jwks(State(s): State<Arc<GoogleState>>) -> Response {
    axum::Json(CoreJsonWebKeySet::new(vec![s.key.as_verification_key()])).into_response()
}

async fn g_authorize(State(s): State<Arc<GoogleState>>, Query(q): Query<Pairs>) -> Response {
    let (Some(redirect_uri), Some(state)) = (param(&q, "redirect_uri"), param(&q, "state")) else {
        return (StatusCode::BAD_REQUEST, "redirect_uri and state required").into_response();
    };
    let scopes: Vec<&str> = param(&q, "scope").unwrap_or_default().split(' ').collect();
    if param(&q, "client_id") != Some(s.client_id.as_str())
        || param(&q, "response_type") != Some("code")
        || !scopes.contains(&"openid")
        || param(&q, "code_challenge_method") != Some("S256")
        || param(&q, "nonce").is_none()
    {
        return (StatusCode::BAD_REQUEST, "bad authorization request").into_response();
    }
    if s.deny.load(Ordering::SeqCst) {
        return found(&with_query(
            redirect_uri,
            &[("error", "access_denied"), ("state", state)],
        ));
    }
    let code = crate::random_token();
    s.codes.lock().unwrap_or_else(|e| e.into_inner()).insert(
        code.clone(),
        GoogleCode {
            redirect_uri: redirect_uri.into(),
            challenge: param(&q, "code_challenge").unwrap_or_default().into(),
            nonce: param(&q, "nonce").unwrap_or_default().into(),
            user: s.user.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        },
    );
    found(&with_query(
        redirect_uri,
        &[("code", &code), ("state", state)],
    ))
}

fn oauth_error(error: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({ "error": error })),
    )
        .into_response()
}

/// Client credentials from HTTP Basic or the form.
fn client_credentials(headers: &HeaderMap, form: &Pairs) -> Option<(String, String)> {
    if let Some(basic) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
    {
        use base64::Engine;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(basic)
            .ok()?;
        let s = String::from_utf8(raw).ok()?;
        let (id, secret) = s.split_once(':')?;
        let dec = |x: &str| {
            form_urlencoded::parse(format!("x={x}").as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        return Some((dec(id), dec(secret)));
    }
    Some((
        param(form, "client_id")?.into(),
        param(form, "client_secret")?.into(),
    ))
}

async fn g_token(
    State(s): State<Arc<GoogleState>>,
    headers: HeaderMap,
    Form(f): Form<Pairs>,
) -> Response {
    match client_credentials(&headers, &f) {
        Some((id, secret)) if id == s.client_id && secret == s.client_secret => {}
        _ => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "error": "invalid_client" })),
            )
                .into_response();
        }
    }
    if param(&f, "grant_type") != Some("authorization_code") {
        return oauth_error("unsupported_grant_type");
    }
    let Some(code) =
        param(&f, "code").and_then(|c| s.codes.lock().unwrap_or_else(|e| e.into_inner()).remove(c))
    else {
        return oauth_error("invalid_grant");
    };
    if param(&f, "redirect_uri") != Some(code.redirect_uri.as_str())
        || !ocw_auth::pkce::matches(
            param(&f, "code_verifier").unwrap_or_default(),
            &code.challenge,
        )
    {
        return oauth_error("invalid_grant");
    }
    let now = now_s();
    let nonce = if s.wrong_nonce.load(Ordering::SeqCst) {
        "replayed-nonce".to_owned()
    } else {
        code.nonce
    };
    let header = serde_json::json!({ "alg": "RS256", "kid": s.kid, "typ": "JWT" });
    let claims = serde_json::json!({
        "iss": s.base,
        "sub": code.user.subject,
        "aud": s.client_id,
        "azp": s.client_id,
        "iat": now,
        "exp": now + 3600,
        "nonce": nonce,
        "name": code.user.name,
        "email": code.user.email,
        "email_verified": true,
    });
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let Ok(sig) = s.key.sign(
        &CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        input.as_bytes(),
    ) else {
        return oauth_error("server_error");
    };
    axum::Json(serde_json::json!({
        "access_token": crate::random_token(),
        "token_type": "Bearer",
        "expires_in": 3599,
        "scope": "openid email profile",
        "id_token": format!("{input}.{}", b64(&sig)),
    }))
    .into_response()
}

struct StravaCode {
    redirect_uri: String,
    challenge: Option<String>,
    scope: String,
}

struct StravaState {
    client_id: String,
    client_secret: String,
    athlete: Mutex<(i64, String, String)>,
    codes: Mutex<HashMap<String, StravaCode>>,
    grant_upload: AtomicBool,
    requests: AtomicU32,
    usage: Mutex<(u32, u32)>,
}

/// The fake Strava.
#[derive(Clone)]
pub struct FakeStrava {
    pub base: String,
    state: Arc<StravaState>,
}

impl FakeStrava {
    pub async fn start() -> std::io::Result<Self> {
        let state = Arc::new(StravaState {
            client_id: "12345".into(),
            client_secret: "fake-strava-secret".into(),
            athlete: Mutex::new((4242, "Bea".into(), "Climber".into())),
            codes: Mutex::new(HashMap::new()),
            grant_upload: AtomicBool::new(true),
            requests: AtomicU32::new(0),
            usage: Mutex::new((0, 0)),
        });
        let router = Router::new()
            .route("/oauth/authorize", get(s_authorize))
            .route("/oauth/token", post(s_token))
            .with_state(state.clone());
        let base = spawn(router).await?;
        Ok(Self { base, state })
    }

    pub fn config(&self) -> StravaConfig {
        StravaConfig {
            client_id: self.state.client_id.clone(),
            client_secret: self.state.client_secret.clone(),
            client_secret_env: None,
            authorize_url: format!("{}/oauth/authorize", self.base),
            token_url: format!("{}/oauth/token", self.base),
            ask_upload: true,
            pkce: true,
            limit_15min: 200,
            limit_day: 2000,
        }
    }

    pub fn set_athlete(&self, id: i64, first: &str, last: &str) {
        *self.state.athlete.lock().unwrap_or_else(|e| e.into_inner()) =
            (id, first.into(), last.into());
    }

    /// The athlete unticks the upload permission.
    pub fn grant_upload(&self, on: bool) {
        self.state.grant_upload.store(on, Ordering::SeqCst);
    }

    /// Token requests served.
    pub fn requests(&self) -> u32 {
        self.state.requests.load(Ordering::SeqCst)
    }

    /// The usage the rate-limit headers report.
    pub fn set_usage(&self, fifteen: u32, day: u32) {
        *self.state.usage.lock().unwrap_or_else(|e| e.into_inner()) = (fifteen, day);
    }
}

async fn s_authorize(State(s): State<Arc<StravaState>>, Query(q): Query<Pairs>) -> Response {
    let (Some(redirect_uri), Some(state)) = (param(&q, "redirect_uri"), param(&q, "state")) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    if param(&q, "client_id") != Some(s.client_id.as_str())
        || param(&q, "response_type") != Some("code")
    {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    }
    let requested = param(&q, "scope").unwrap_or("read");
    let scope: Vec<&str> = requested
        .split(',')
        .filter(|x| *x != "activity:write" || s.grant_upload.load(Ordering::SeqCst))
        .collect();
    let scope = scope.join(",");
    let code = crate::random_token();
    s.codes.lock().unwrap_or_else(|e| e.into_inner()).insert(
        code.clone(),
        StravaCode {
            redirect_uri: redirect_uri.into(),
            challenge: param(&q, "code_challenge").map(str::to_owned),
            scope: scope.clone(),
        },
    );
    found(&with_query(
        redirect_uri,
        &[("state", state), ("code", &code), ("scope", &scope)],
    ))
}

async fn s_token(State(s): State<Arc<StravaState>>, Form(f): Form<Pairs>) -> Response {
    let n = s.requests.fetch_add(1, Ordering::SeqCst) + 1;
    let (u15, uday) = *s.usage.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = if param(&f, "client_id") != Some(s.client_id.as_str())
        || param(&f, "client_secret") != Some(s.client_secret.as_str())
    {
        (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({ "message": "Authorization Error" })),
        )
            .into_response()
    } else {
        match param(&f, "code")
            .and_then(|c| s.codes.lock().unwrap_or_else(|e| e.into_inner()).remove(c))
        {
            Some(code)
                if param(&f, "redirect_uri").is_none_or(|u| u == code.redirect_uri)
                    && code.challenge.as_deref().is_none_or(|c| {
                        ocw_auth::pkce::matches(param(&f, "code_verifier").unwrap_or_default(), c)
                    }) =>
            {
                let (id, first, last) = s.athlete.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let now = now_s();
                let _ = code.scope;
                axum::Json(serde_json::json!({
                    "token_type": "Bearer",
                    "expires_at": now + 21_600,
                    "expires_in": 21_600,
                    "refresh_token": crate::random_token(),
                    "access_token": crate::random_token(),
                    "athlete": { "id": id, "firstname": first, "lastname": last },
                }))
                .into_response()
            }
            _ => oauth_error("invalid_grant"),
        }
    };
    let h = r.headers_mut();
    h.insert("x-ratelimit-limit", HeaderValue::from_static("200,2000"));
    if let Ok(v) = HeaderValue::from_str(&format!("{},{}", u15.max(n), uday.max(n))) {
        h.insert("x-ratelimit-usage", v);
    }
    r
}

/// One mail the fake SMTP server took.
#[derive(Debug, Clone)]
pub struct Received {
    pub from: String,
    pub to: Vec<String>,
    /// The message as sent (headers and MIME body).
    pub data: String,
}

impl Received {
    /// The decoded text/plain part (quoted-printable or base64 undone).
    pub fn text(&self) -> String {
        mime_part(&self.data, "text/plain")
    }

    /// The decoded text/html part.
    pub fn html(&self) -> String {
        mime_part(&self.data, "text/html")
    }

    /// The decoded `Subject:` header.
    pub fn subject(&self) -> String {
        let line = self
            .data
            .lines()
            .find_map(|l| l.strip_prefix("Subject: "))
            .unwrap_or_default();
        decode_words(line)
    }

    /// The first link starting with `prefix` in the text part.
    pub fn link(&self, prefix: &str) -> Option<String> {
        let t = self.text();
        let start = t.find(prefix)?;
        let end = t[start..]
            .find(|c: char| c.is_whitespace())
            .map_or(t.len(), |i| start + i);
        Some(t[start..end].to_owned())
    }
}

fn b64_decode(s: &str) -> Vec<u8> {
    use base64::Engine;
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean)
        .unwrap_or_default()
}

fn qp_decode(s: &str) -> Vec<u8> {
    let s = s.replace("=\r\n", "").replace("=\n", "");
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'='
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `=?utf-8?b?…?=` / `=?utf-8?q?…?=` words of a header.
fn decode_words(h: &str) -> String {
    let mut out = String::new();
    for w in h.split_whitespace() {
        let lower = w.to_ascii_lowercase();
        if lower.starts_with("=?utf-8?b?") && w.ends_with("?=") {
            out.push_str(&String::from_utf8_lossy(&b64_decode(&w[10..w.len() - 2])));
        } else if lower.starts_with("=?utf-8?q?") && w.ends_with("?=") {
            let q = w[10..w.len() - 2].replace('_', " ");
            out.push_str(&String::from_utf8_lossy(&qp_decode(&q)));
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

/// The `boundary=` values of a message's multipart headers.
fn boundaries(data: &str) -> Vec<String> {
    let lower = data.to_ascii_lowercase();
    lower
        .match_indices("boundary=")
        .map(|(i, m)| {
            let v = &data[i + m.len()..];
            match v.strip_prefix('"') {
                Some(q) => q.split('"').next().unwrap_or(""),
                None => v
                    .split(|c: char| c == ';' || c.is_whitespace())
                    .next()
                    .unwrap_or(""),
            }
            .to_owned()
        })
        .filter(|b| !b.is_empty())
        .collect()
}

/// The body of the first MIME part of `kind`, decoded.
fn mime_part(data: &str, kind: &str) -> String {
    let data = data.replace("\r\n", "\n");
    let Some(at) = data
        .to_ascii_lowercase()
        .find(&format!("content-type: {kind}"))
    else {
        return String::new();
    };
    let part = &data[at..];
    let (head, rest) = part.split_once("\n\n").unwrap_or((part, ""));
    // The part ends at the next line with one of the message's boundaries
    // (`--boundary` or `--boundary--`), not at any line that starts with
    // `--`: a wrapped line of the text may (a link's token with `--`).
    let bounds = boundaries(&data);
    let end = rest
        .split_inclusive('\n')
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len();
            Some((start, line.trim_end()))
        })
        .find(|(_, l)| {
            l.strip_prefix("--").is_some_and(|b| {
                let b = b.strip_suffix("--").unwrap_or(b);
                bounds.iter().any(|x| x == b)
            })
        })
        .map_or(rest.len(), |(start, _)| start);
    let body = rest[..end].strip_suffix('\n').unwrap_or(&rest[..end]);
    let enc = head.to_ascii_lowercase();
    let bytes = if enc.contains("content-transfer-encoding: base64") {
        b64_decode(body)
    } else if enc.contains("content-transfer-encoding: quoted-printable") {
        qp_decode(body)
    } else {
        body.as_bytes().to_vec()
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A fake SMTP server on the loopback interface (spec 9.2 H4 tests: no
/// network): takes every mail, or refuses the next ones with a given code
/// (4xx: try again later, 5xx: refused for good).
#[derive(Clone)]
pub struct FakeSmtp {
    pub addr: String,
    received: Arc<Mutex<Vec<Received>>>,
    refuse: Arc<Mutex<std::collections::VecDeque<u16>>>,
}

impl FakeSmtp {
    /// Starts it on a free loopback port (inside a Tokio runtime).
    pub async fn start() -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let me = Self {
            addr: listener.local_addr()?.to_string(),
            received: Arc::default(),
            refuse: Arc::default(),
        };
        let m = me.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let m = m.clone();
                tokio::spawn(async move {
                    let _ = m.session(sock).await;
                });
            }
        });
        Ok(me)
    }

    async fn session(&self, sock: tokio::net::TcpStream) -> std::io::Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (r, mut w) = sock.into_split();
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"220 fake-smtp.localhost ESMTP\r\n").await?;
        let (mut from, mut to) = (String::new(), Vec::new());
        while let Some(line) = lines.next_line().await? {
            let upper = line.to_ascii_uppercase();
            let reply: String = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                "250-fake-smtp.localhost\r\n250 8BITMIME".into()
            } else if upper.starts_with("MAIL FROM:") {
                from = line[10..].trim().trim_matches(['<', '>']).to_owned();
                to.clear();
                "250 OK".into()
            } else if upper.starts_with("RCPT TO:") {
                let code = self
                    .refuse
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pop_front();
                match code {
                    Some(c) => format!(
                        "{c} {} refused (fake)",
                        if c >= 500 { "5.1.1" } else { "4.7.1" }
                    ),
                    None => {
                        to.push(
                            line[8..]
                                .split_whitespace()
                                .next()
                                .unwrap_or("")
                                .trim_matches(['<', '>'])
                                .to_owned(),
                        );
                        "250 OK".into()
                    }
                }
            } else if upper == "DATA" {
                w.write_all(b"354 go on\r\n").await?;
                let mut data = String::new();
                while let Some(l) = lines.next_line().await? {
                    if l == "." {
                        break;
                    }
                    data.push_str(l.strip_prefix('.').unwrap_or(&l));
                    data.push_str("\r\n");
                }
                self.received
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Received {
                        from: from.clone(),
                        to: to.clone(),
                        data,
                    });
                "250 queued".into()
            } else if upper == "QUIT" {
                w.write_all(b"221 bye\r\n").await?;
                return Ok(());
            } else {
                "250 OK".into()
            };
            w.write_all(format!("{reply}\r\n").as_bytes()).await?;
        }
        Ok(())
    }

    /// The next `n` recipients are refused with `code`.
    pub fn refuse(&self, code: u16, n: usize) {
        let mut r = self.refuse.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..n {
            r.push_back(code);
        }
    }

    /// The mails taken so far.
    pub fn received(&self) -> Vec<Received> {
        self.received
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The mails to `to`, oldest first.
    pub fn to(&self, to: &str) -> Vec<Received> {
        self.received()
            .into_iter()
            .filter(|m| m.to.iter().any(|t| t.eq_ignore_ascii_case(to)))
            .collect()
    }

    /// The `[mail]` section that sends here (no mailer task: the tests
    /// deliver with `AuthService::deliver_mail`).
    pub fn config(&self) -> crate::config::MailConfig {
        crate::config::MailConfig {
            smtp: self.addr.clone(),
            from: "Open Cycling World <noreply@example.org>".into(),
            poll_s: 0,
            ..crate::config::MailConfig::default()
        }
    }
}

/// A backend with both fakes, for `ocw-server --auth-dev`, the
/// screenshots and the browser test.
pub struct DevBackend {
    pub service: Arc<AuthService>,
    pub issuer: String,
    pub google: FakeGoogle,
    pub strava: FakeStrava,
}

impl DevBackend {
    /// Starts the fakes and the backend on `listen` (`127.0.0.1:0`: any
    /// port). `web` is the browser app's page and origin, allowed as its
    /// redirect URI.
    pub async fn start(listen: &str, web: Option<(String, String)>) -> Result<Self, String> {
        Self::start_with(listen, web, None).await
    }

    /// [`Self::start`] with e-mail accounts whose mail goes to `mail` (a
    /// [`FakeSmtp`]'s config; tests of the apps' generic sign-in through
    /// the server's choice page). `None`: `OCW_AUTH_DEV_MAIL_DIR` decides.
    pub async fn start_with(
        listen: &str,
        web: Option<(String, String)>,
        mail: Option<crate::config::MailConfig>,
    ) -> Result<Self, String> {
        let google = FakeGoogle::start().await.map_err(|e| e.to_string())?;
        let strava = FakeStrava::start().await.map_err(|e| e.to_string())?;
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .map_err(|e| format!("{listen}: {e}"))?;
        let addr: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;
        let issuer = format!("http://{addr}");
        let mut cfg = Config::dev(&issuer);
        cfg.google = Some(google.config());
        // OCW_AUTH_DEV_STRAVA=off: Google and e-mail only, as the public
        // server offers them (Strava is postponed, 9.2 H3) – the e-mail
        // sign-in's browser test and its pictures.
        if std::env::var("OCW_AUTH_DEV_STRAVA").as_deref() != Ok("off") {
            cfg.strava = Some(strava.config());
        }
        let mut clients = Config::default_clients();
        if let Some((page, origin)) = web
            && let Some(c) = clients.iter_mut().find(|c| c.id == ocw_auth::CLIENT_WEB)
        {
            // The account page's Workshop / Dressing room open this page,
            // signing in here (9.2.1 P5).
            cfg.ride_app = Some(format!("{page}?auth={issuer}"));
            c.redirect_uris.push(page);
            c.origins.push(origin);
        }
        cfg.clients = clients;
        cfg.rate_limit.per_minute = 600;
        // The portrait worker in development (9.2.1 P4): with
        // OCW_PORTRAIT_TOKEN set, `ocw-portrait serve` renders here – after
        // 2 s instead of 10, an account again after 5 s instead of a
        // minute (the browser test waits for it).
        cfg.portraits.debounce_s = 2;
        cfg.portraits.per_account_s = 5;
        // The account page's *Download OCW* in development (9.2 H6): with
        // OCW_AUTH_DEV_LATEST set, that releases/latest.json (a path).
        if let Some(latest) = std::env::var("OCW_AUTH_DEV_LATEST")
            .ok()
            .filter(|p| !p.is_empty())
        {
            cfg.downloads.latest = Some(latest);
            cfg.downloads.play = Some("https://newkit.github.io/OCW/".into());
        }
        // E-mail accounts in development (9.2 H5): with
        // OCW_AUTH_DEV_MAIL_DIR set, the mails are files there (nothing is
        // sent; the screenshots read the links from them).
        if mail.is_some() {
            cfg.mail = mail;
        } else if let Some(dir) =
            std::env::var_os("OCW_AUTH_DEV_MAIL_DIR").filter(|d| !d.is_empty())
        {
            cfg.mail = Some(crate::config::MailConfig {
                transport: crate::config::MailTransport::Dir,
                dir: Some(dir.into()),
                poll_s: 1,
                ..crate::config::MailConfig::default()
            });
        }
        let service = Arc::new(AuthService::new(cfg)?);
        let s = service.clone();
        tokio::spawn(async move {
            let _ = crate::serve(s, listener).await;
        });
        Ok(Self {
            service,
            issuer,
            google,
            strava,
        })
    }

    /// Adds a client (tests).
    pub fn client(id: &str, loopback: bool, device: bool) -> ClientConfig {
        ClientConfig {
            id: id.into(),
            name: id.into(),
            redirect_uris: Vec::new(),
            loopback_path: loopback.then(|| ocw_auth::client::LOOPBACK_PATH.into()),
            device,
            origins: Vec::new(),
        }
    }
}

/// The user's browser in tests: follows redirects, keeps cookies, submits
/// forms. Synchronous (call it outside the Tokio runtime's threads).
#[derive(Default)]
pub struct TestBrowser {
    /// name → (value, `SameSite=Strict`).
    cookies: Mutex<HashMap<String, (String, bool)>>,
    /// Every `Set-Cookie` line received, in order (the flags' tests).
    pub set_cookies: Mutex<Vec<String>>,
    /// The `Accept-Language` sent (none by default).
    language: Mutex<Option<String>>,
    /// The `Referrer-Policy` of the page last shown.
    referrer_policy: Mutex<Option<String>>,
    /// Every URL visited, in order.
    pub visited: Mutex<Vec<String>>,
    /// The `User-Agent` sent (default: Firefox on Linux).
    user_agent: Mutex<Option<String>>,
}

/// The `User-Agent` a [`TestBrowser`] sends unless told otherwise.
pub const FIREFOX_LINUX: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";

/// How a request of [`TestBrowser`] comes about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Nav {
    /// Typed, a bookmark, or opened by an app.
    Direct,
    /// A link on another site (a webmail).
    CrossSite,
    /// A form on the page last shown.
    Form,
}

fn origin_of(url: &str) -> &str {
    let after = url.find("://").map_or(0, |i| i + 3);
    url[after..].find('/').map_or(url, |i| &url[..after + i])
}

/// A page the browser ended on.
#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub status: u16,
    pub body: String,
}

impl TestBrowser {
    pub fn new() -> Self {
        Self::default()
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into()
    }

    /// The cookies a request carries: on a navigation from another site
    /// only those that are not `SameSite=Strict` (`Lax` goes along with a
    /// top-level navigation).
    fn cookie_header(&self, cross_site: bool) -> String {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, (_, strict))| !(cross_site && *strict))
            .map(|(k, (v, _))| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn keep_cookies(&self, headers: &http::HeaderMap) {
        for v in headers.get_all(header::SET_COOKIE) {
            let Ok(line) = v.to_str() else { continue };
            self.set_cookies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(line.to_owned());
            let lower = line.to_ascii_lowercase();
            let strict = lower.contains("samesite=strict");
            let gone = lower.contains("max-age=0");
            if let Some((k, v)) = line.split(';').next().and_then(|kv| kv.split_once('=')) {
                let mut c = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
                if gone {
                    c.remove(k.trim());
                } else {
                    c.insert(k.trim().into(), (v.trim().into(), strict));
                }
            }
        }
    }

    /// A cookie's value as the browser keeps it.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .map(|(v, _)| v.clone())
    }

    /// Sets a cookie by hand (another browser's stolen or forged one).
    pub fn put_cookie(&self, name: &str, value: &str, strict: bool) {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), (value.into(), strict));
    }

    /// Another browser and system (`User-Agent`).
    pub fn set_user_agent(&self, ua: &str) {
        *self.user_agent.lock().unwrap_or_else(|e| e.into_inner()) = Some(ua.into());
    }

    /// The browser's languages (`Accept-Language`).
    pub fn set_language(&self, accept: &str) {
        *self.language.lock().unwrap_or_else(|e| e.into_inner()) = Some(accept.into());
    }

    fn resolve(base: &str, location: &str) -> String {
        if location.starts_with("http://") || location.starts_with("https://") {
            return location.into();
        }
        let origin_end = base.find("://").map_or(0, |i| i + 3);
        let host_end = base[origin_end..]
            .find('/')
            .map_or(base.len(), |i| origin_end + i);
        if location.starts_with('/') {
            format!("{}{location}", &base[..host_end])
        } else {
            let path_end = base
                .rfind('/')
                .filter(|&i| i >= host_end)
                .unwrap_or(base.len());
            format!("{}/{location}", &base[..path_end])
        }
    }

    /// One request like a browser sends it. `how` decides what a real
    /// browser adds: the cookies (`SameSite=Strict` ones are not sent on a
    /// navigation from another site), `Sec-Fetch-Site` and, for a form, the
    /// `Origin` – `null` when the page that holds the form was served with
    /// `Referrer-Policy: no-referrer` (Fetch, "append a request `Origin`
    /// header"; Chromium and Firefox do this).
    fn send(
        &self,
        method: &str,
        url: &str,
        form: Option<&str>,
        how: Nav,
    ) -> Result<(u16, Option<String>, String), String> {
        self.visited
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(url.to_owned());
        let mut b = http::Request::builder().method(method).uri(url);
        let cookies = self.cookie_header(how == Nav::CrossSite);
        if !cookies.is_empty() {
            b = b.header(header::COOKIE, cookies);
        }
        if let Some(l) = self
            .language
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            b = b.header(header::ACCEPT_LANGUAGE, l);
        }
        let ua = self
            .user_agent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| FIREFOX_LINUX.to_owned());
        b = b.header(header::USER_AGENT, ua);
        b = b.header(
            "sec-fetch-site",
            match how {
                Nav::Direct => "none",
                Nav::CrossSite => "cross-site",
                Nav::Form => "same-origin",
            },
        );
        if how == Nav::Form {
            let policy = self
                .referrer_policy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let origin = if policy.as_deref() == Some("no-referrer") {
                "null".to_owned()
            } else {
                origin_of(url).to_owned()
            };
            b = b.header(header::ORIGIN, origin);
        }
        let body = form.unwrap_or_default().as_bytes().to_vec();
        if form.is_some() {
            b = b.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let req = b.body(body).map_err(|e| e.to_string())?;
        let resp = Self::agent().run(req).map_err(|e| format!("{url}: {e}"))?;
        let (parts, mut body) = resp.into_parts();
        self.keep_cookies(&parts.headers);
        // The page now shown decides the Origin of its forms.
        *self
            .referrer_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = parts
            .headers
            .get(header::REFERRER_POLICY)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_ascii_lowercase());
        let location = parts
            .headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(|l| Self::resolve(url, l));
        let text = body.read_to_string().unwrap_or_default();
        Ok((parts.status.as_u16(), location, text))
    }

    /// Follows redirects; a redirect after a form or a link from another
    /// site stays a navigation of that kind.
    fn follow(
        &self,
        mut status: u16,
        mut location: Option<String>,
        mut url: String,
        mut body: String,
        how: Nav,
    ) -> Result<Page, String> {
        let how = if how == Nav::Form { Nav::Direct } else { how };
        for _ in 0..20 {
            match (status, location.take()) {
                (301..=303 | 307 | 308, Some(next)) => {
                    let (s, l, b) = self.send("GET", &next, None, how)?;
                    (status, location, body, url) = (s, l, b, next);
                }
                _ => return Ok(Page { url, status, body }),
            }
        }
        Err("too many redirects".into())
    }

    /// Opens `url` and follows the redirects until one goes to a URL
    /// starting with `stop` (the app's redirect URI): returns that URL.
    pub fn open_until(&self, url: &str, stop: &str) -> Result<String, String> {
        let mut next = url.to_owned();
        for _ in 0..20 {
            let (status, location, body) = self.send("GET", &next, None, Nav::Direct)?;
            match location {
                Some(l) if (300..400).contains(&status) => {
                    if l.starts_with(stop) {
                        return Ok(l);
                    }
                    next = l;
                }
                _ => {
                    return Err(format!(
                        "ended on {next} ({status}): {}",
                        body.chars().take(300).collect::<String>()
                    ));
                }
            }
        }
        Err("too many redirects".into())
    }

    /// Opens `url` (typed, or from an app) and follows the redirects.
    pub fn open(&self, url: &str) -> Result<Page, String> {
        let (s, l, b) = self.send("GET", url, None, Nav::Direct)?;
        self.follow(s, l, url.to_owned(), b, Nav::Direct)
    }

    /// Opens `url` from a link on another site – a mailed link clicked in
    /// a webmail: a cross-site top-level navigation, so the browser sends
    /// none of our `SameSite=Strict` cookies.
    pub fn open_from_other_site(&self, url: &str) -> Result<Page, String> {
        let (s, l, b) = self.send("GET", url, None, Nav::CrossSite)?;
        self.follow(s, l, url.to_owned(), b, Nav::CrossSite)
    }

    /// Forgets every cookie (expired, or another browser).
    pub fn clear_cookies(&self) {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Submits a form of the page last shown, like the browser would (its
    /// `Origin` as that page's referrer policy makes it).
    pub fn submit(&self, url: &str, pairs: &[(&str, &str)]) -> Result<Page, String> {
        let (s, l, b) = self.send("POST", url, Some(&ocw_auth::client::form(pairs)), Nav::Form)?;
        self.follow(s, l, url.to_owned(), b, Nav::Form)
    }

    /// Submits a form and follows the redirects until one goes to a URL
    /// starting with `stop` (the app's redirect URI): `Ok(that URL)`, or
    /// `Err(the page it ended on)`.
    pub fn submit_until(
        &self,
        url: &str,
        pairs: &[(&str, &str)],
        stop: &str,
    ) -> Result<String, Page> {
        let fail = |e: String| Page {
            url: url.to_owned(),
            status: 0,
            body: e,
        };
        let (mut status, mut location, mut body) = self
            .send("POST", url, Some(&ocw_auth::client::form(pairs)), Nav::Form)
            .map_err(fail)?;
        let mut at = url.to_owned();
        for _ in 0..20 {
            match location.take() {
                Some(l) if (300..400).contains(&status) => {
                    if l.starts_with(stop) {
                        return Ok(l);
                    }
                    (status, location, body) =
                        self.send("GET", &l, None, Nav::Direct).map_err(fail)?;
                    at = l;
                }
                _ => break,
            }
        }
        Err(Page {
            url: at,
            status,
            body,
        })
    }

    /// The first link (`href`, unescaped) on a page whose URL contains
    /// `needle` (e.g. `google`: the choice page's way to Google, whatever
    /// the page looks like).
    pub fn link_containing(body: &str, needle: &str) -> Option<String> {
        body.split("href=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .map(|h| h.replace("&amp;", "&"))
            .find(|h| h.to_ascii_lowercase().contains(needle))
    }

    /// The `action` (unescaped) of the first form on a page that has a
    /// field `name` (e.g. `password`: the e-mail sign-in, wherever the
    /// page puts it).
    pub fn form_with_field(body: &str, name: &str) -> Option<String> {
        let field = format!("name=\"{name}\"");
        body.split("<form").skip(1).find_map(|f| {
            let f = f.split("</form>").next()?;
            if !f.contains(&field) {
                return None;
            }
            let at = f.find("action=\"")? + 8;
            let end = f[at..].find('"')? + at;
            Some(f[at..end].replace("&amp;", "&"))
        })
    }

    /// The value of a hidden form field on a page.
    pub fn field(body: &str, name: &str) -> Option<String> {
        let needle = format!("name=\"{name}\" value=\"");
        let start = body.find(&needle)? + needle.len();
        let end = body[start..].find('"')? + start;
        Some(body[start..end].to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_locations() {
        assert_eq!(
            TestBrowser::resolve("http://a:1/device", "device/confirm"),
            "http://a:1/device/confirm"
        );
        assert_eq!(TestBrowser::resolve("http://a:1/x/y", "/z"), "http://a:1/z");
        assert_eq!(
            TestBrowser::resolve("http://a:1", "http://b/c"),
            "http://b/c"
        );
        assert_eq!(
            TestBrowser::field(r#"<input type="hidden" name="csrf" value="abc">"#, "csrf")
                .as_deref(),
            Some("abc")
        );
    }

    /// A mailed link is read whole wherever its token has `--`: the
    /// quoted-printable text wraps the long link line, and a wrapped line
    /// that starts with `--` is not the end of the MIME part (only the
    /// message's boundary is). Before, the part ended there, the link was
    /// cut to `…=` and its page said "This link has expired"
    /// (`every_sign_in_page_offers_email_beside_google`, email.rs:274,
    /// once on Win11Builder, 2026-12-06: one token in about 4,000).
    #[test]
    fn a_mailed_link_with_dashes_at_a_line_wrap_is_read_whole() {
        let from: lettre::message::Mailbox = "OCW <noreply@example.org>".parse().unwrap();
        let prefix = "http://127.0.0.1:49155/confirm?token=";
        for k in 0..42 {
            let token = format!("{}--{}", "A".repeat(k), "b".repeat(41 - k));
            let link = format!("{prefix}{token}");
            let mail = crate::templates::confirm(
                crate::templates::Lang::En,
                "ada.rider@example.org",
                "Ada Rider",
                &link,
            );
            let m = crate::mail::message(&from, &mail).unwrap();
            let r = Received {
                from: "noreply@example.org".into(),
                to: vec!["ada.rider@example.org".into()],
                data: String::from_utf8(m.formatted()).unwrap(),
            };
            assert_eq!(r.link(prefix).as_deref(), Some(link.as_str()), "k = {k}");
            assert!(r.html().contains(&token), "k = {k}");
        }
    }
}
