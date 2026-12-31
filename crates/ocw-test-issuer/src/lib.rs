//! A small fake sign-in issuer for the apps' tests (spec 11.4: in-process,
//! loopback only, made-up people).
//!
//! It answers the interfaces the apps call (spec 9.1, 9.2): the discovery
//! document, `/authorize` (a choice page without a provider, else straight
//! back to the app's redirect with a code – the fake providers approve at
//! once), `/token` (the authorization code with PKCE, refresh with
//! rotation and reuse detection, the device flow, the one-time sign-in
//! codes of the account page), `/revoke`, `/userinfo`, `/jwks`, the
//! account API (`/account/link`, `/account/providers/…`, `/account/export`,
//! `DELETE /account`), the device confirmation page, the workshop
//! (`/workshop` and its actions), `/rides/summary` and `/account/rider`.
//! The rules are simple stand-ins (the catalogue's prices, every starter
//! bike, the hearts of `ocw_core::hearts::earned`) – what the hosted
//! accounts service checks is its own business and tested there.
//!
//! ```no_run
//! let issuer = ocw_test_issuer::TestIssuer::start().unwrap();
//! // The apps sign in at `issuer.issuer`; the fake Google signs in
//! // "Ada Rider", the fake Strava "Bea Climber".
//! let verifier = issuer.verifier();
//! ```

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use ocw_account_api::rides::{RideAnswer, RideStatus, RideSummary};
use ocw_account_api::workshop::{
    Action, ActionAnswer, ApiError, Garage, LedgerEntry, Reason, WorkshopState,
};
use ocw_auth::Provider;
use ocw_auth::jwt::{AccessClaims, IdClaims, Jwk, Jwks, TYP_ACCESS, TYP_ID, key_id, sign};
use ocw_auth::oidc::{
    DeviceAuthorization, Discovery, ErrorResponse, LinkTicket, LinkedProvider, TokenResponse,
    UserInfo,
};

/// How long an access token is good (s).
pub const ACCESS_S: i64 = 900;

/// Which app a one-time sign-in code is for (spec 9.2 *Sign-in from the
/// account page*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppKind {
    /// *Ride in the browser*.
    Web,
    /// *Open in the desktop app*.
    Desktop,
    /// *Sign in a kiosk or another device*: any app takes it.
    Device,
}

/// A fake provider's current user (who the next sign-in there is).
#[derive(Debug, Clone)]
struct FakeUser {
    subject: String,
    name: String,
    email: Option<String>,
}

#[derive(Debug, Clone)]
struct Account {
    id: String,
    name: String,
    email: Option<String>,
    /// (provider, subject at the provider, name there, linked at).
    links: Vec<(Provider, String, String, i64)>,
    hearts: i64,
    garage: Garage,
    ledger: Vec<LedgerEntry>,
    rides: BTreeMap<String, RideAnswer>,
    answers: BTreeMap<String, String>,
    rider: Option<ocw_account_api::rider::RiderDoc>,
    auth_time: i64,
}

struct Code {
    account: String,
    client: String,
    redirect_uri: String,
    challenge: String,
    nonce: Option<String>,
}

struct Refresh {
    account: String,
    client: String,
    family: u64,
    used: bool,
}

enum DeviceState {
    Pending,
    Approved(String),
    Denied,
}

struct Device {
    user_code: String,
    client: String,
    state: DeviceState,
}

#[derive(Default)]
struct State {
    accounts: Vec<Account>,
    users: BTreeMap<&'static str, FakeUser>,
    codes: BTreeMap<String, Code>,
    refresh: BTreeMap<String, Refresh>,
    revoked_families: Vec<u64>,
    next_family: u64,
    link_tickets: BTreeMap<String, (String, String)>,
    devices: BTreeMap<String, Device>,
    signin_codes: BTreeMap<String, (String, AppKind, bool)>,
    next_account: u32,
    /// What happens to the workshop's next requests.
    faults: std::collections::VecDeque<Fault>,
    /// The idempotency keys of the workshop's requests, as they came.
    keys: Vec<String>,
}

/// What a test lets happen to a request of the workshop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Done, but its answer gets lost on the way.
    AnswerLost,
    /// Lost on the way there.
    RequestLost,
    /// The access token expired before this try reached the workshop.
    Expired,
    /// Done, answered so late (ms).
    Slow(u64),
    Refused(String),
}

struct Shared {
    issuer: String,
    key: SigningKey,
    state: Mutex<State>,
}

/// The running fake issuer (it serves until the process ends).
pub struct TestIssuer {
    /// Its issuer URL (`http://127.0.0.1:PORT`, no trailing slash).
    pub issuer: String,
    shared: Arc<Shared>,
}

fn random_text() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("the OS random source works");
    ocw_auth::random_token(&b)
}

/// Seconds since the epoch.
pub fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl TestIssuer {
    /// Starts it on an ephemeral loopback port.
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let issuer = format!("http://{}", listener.local_addr()?);
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).expect("the OS random source works");
        let mut state = State::default();
        state.users.insert(
            "google",
            FakeUser {
                subject: "g-ada".into(),
                name: "Ada Rider".into(),
                email: Some("ada.rider@example.org".into()),
            },
        );
        state.users.insert(
            "strava",
            FakeUser {
                subject: "s-bea".into(),
                name: "Bea Climber".into(),
                email: None,
            },
        );
        let shared = Arc::new(Shared {
            issuer: issuer.clone(),
            key: SigningKey::from_bytes(&seed),
            state: Mutex::new(state),
        });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("ocw-test-issuer".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    let s = s.clone();
                    std::thread::spawn(move || {
                        let _ = serve(&s, conn);
                    });
                }
            })?;
        Ok(Self { issuer, shared })
    }

    /// Who the fake provider signs in next (`provider`: google or strava).
    pub fn set_user(&self, provider: Provider, subject: &str, name: &str, email: Option<&str>) {
        let key = match provider {
            Provider::Strava => "strava",
            _ => "google",
        };
        self.shared.lock().users.insert(
            key,
            FakeUser {
                subject: subject.into(),
                name: name.into(),
                email: email.map(str::to_owned),
            },
        );
    }

    /// A verifier of its access tokens, as a game server checks them.
    pub fn verifier(&self) -> ocw_auth::Verifier {
        ocw_auth::Verifier::new(&self.issuer, ocw_auth::DEFAULT_AUDIENCE, self.shared.jwks())
    }

    /// A one-time sign-in code of `account` for `kind` (the account page's
    /// *Open in the app*).
    /// A one-time sign-in code of `account` for `kind` of app, as the
    /// account page shows it: 12 consonants as `XXXX-XXXX-XXXX` (typed in
    /// any case, with or without dashes).
    pub fn new_signin_code(&self, account: &str, kind: AppKind) -> String {
        const CHARS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
        let mut b = [0u8; 12];
        getrandom::fill(&mut b).expect("the OS random source works");
        let code: String = b
            .iter()
            .map(|x| CHARS[*x as usize % CHARS.len()] as char)
            .collect();
        self.shared
            .lock()
            .signin_codes
            .insert(code.clone(), (account.to_owned(), kind, false));
        format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..])
    }

    /// What happens to the next requests of the workshop, in this order;
    /// the ones after it are answered at once.
    pub fn workshop_faults(&self, f: impl IntoIterator<Item = Fault>) {
        self.shared.lock().faults = f.into_iter().collect();
    }

    /// The idempotency keys of the workshop's requests since the last call.
    pub fn workshop_keys(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.lock().keys)
    }

    /// The garages and ledgers, as a test changes or reads them: `f` gets
    /// the one account's.
    pub fn with_garage<R>(&self, f: impl FnOnce(&mut Garage, &[LedgerEntry]) -> R) -> R {
        let mut st = self.shared.lock();
        let a = st.accounts.first_mut().expect("someone signed in");
        f(&mut a.garage, &a.ledger)
    }

    /// The account's balance (the sum of its ledger).
    pub fn hearts(&self, account: &str) -> Option<i64> {
        let st = self.shared.lock();
        st.accounts
            .iter()
            .find(|a| a.id == account)
            .map(|a| a.hearts)
    }

    /// The first account has `hearts` (ridden for elsewhere).
    pub fn set_hearts(&self, hearts: i64) {
        let mut st = self.shared.lock();
        let a = st.accounts.first_mut().expect("someone signed in");
        a.hearts = hearts;
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn kid(&self) -> String {
        key_id(&self.key.verifying_key())
    }

    fn jwks(&self) -> Jwks {
        let k = self.key.verifying_key();
        Jwks {
            keys: vec![Jwk::ed25519(&key_id(&k), &k)],
        }
    }

    fn tokens(&self, st: &mut State, account: &str, client: &str, nonce: Option<String>) -> String {
        let a = st
            .accounts
            .iter()
            .find(|a| a.id == account)
            .cloned()
            .expect("a known account");
        let now = now_s();
        let providers: Vec<String> = a.links.iter().map(|l| l.0.id().to_owned()).collect();
        let access = AccessClaims {
            iss: self.issuer.clone(),
            sub: a.id.clone(),
            aud: ocw_auth::DEFAULT_AUDIENCE.into(),
            exp: now + ACCESS_S,
            iat: now,
            jti: random_text(),
            client_id: client.into(),
            scope: ocw_auth::oidc::APP_SCOPE.into(),
            name: a.name.clone(),
            auth_time: a.auth_time,
            providers: providers.clone(),
        };
        let id = IdClaims {
            iss: self.issuer.clone(),
            sub: a.id.clone(),
            aud: client.into(),
            exp: now + ACCESS_S,
            iat: now,
            auth_time: a.auth_time,
            nonce,
            name: a.name.clone(),
            providers,
        };
        st.next_family += 1;
        let family = st.next_family;
        let refresh = random_text();
        st.refresh.insert(
            refresh.clone(),
            Refresh {
                account: a.id.clone(),
                client: client.into(),
                family,
                used: false,
            },
        );
        serde_json::to_string(&TokenResponse {
            access_token: sign(&access, &self.key, &self.kid(), TYP_ACCESS),
            token_type: "Bearer".into(),
            expires_in: ACCESS_S,
            refresh_token: Some(refresh),
            id_token: Some(sign(&id, &self.key, &self.kid(), TYP_ID)),
            scope: Some(ocw_auth::oidc::APP_SCOPE.into()),
        })
        .unwrap_or_default()
    }

    /// The account behind a bearer token.
    fn bearer(&self, req: &Request) -> Option<String> {
        let token = req.header("authorization")?.strip_prefix("Bearer ")?.trim();
        let v = ocw_auth::Verifier::new(&self.issuer, ocw_auth::DEFAULT_AUDIENCE, self.jwks());
        v.verify(token, now_s()).ok().map(|c| c.sub)
    }
}

impl State {
    /// The account of a provider's identity (made on its first sign-in),
    /// or – with a link ticket's account – that one, the identity linked.
    fn sign_in(&mut self, provider: Provider, user: &FakeUser, link: Option<&str>) -> String {
        let now = now_s();
        if let Some(a) = self.accounts.iter_mut().find(|a| {
            a.links
                .iter()
                .any(|l| l.0 == provider && l.1 == user.subject)
        }) {
            a.auth_time = now;
            return a.id.clone();
        }
        if let Some(id) = link
            && let Some(a) = self.accounts.iter_mut().find(|a| a.id == id)
        {
            a.links
                .push((provider, user.subject.clone(), user.name.clone(), now));
            a.auth_time = now;
            return a.id.clone();
        }
        self.next_account += 1;
        let id = format!("acc-{}", self.next_account);
        let start = ocw_account_api::START_HEARTS;
        self.accounts.push(Account {
            id: id.clone(),
            name: user.name.clone(),
            email: user.email.clone(),
            links: vec![(provider, user.subject.clone(), user.name.clone(), now)],
            hearts: start,
            garage: Garage::starter(&user.name),
            ledger: vec![LedgerEntry {
                at: now,
                delta: start,
                reason: Reason::Start,
                reference: String::new(),
            }],
            rides: BTreeMap::new(),
            answers: BTreeMap::new(),
            rider: None,
            auth_time: now,
        });
        id
    }

    fn account(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }
}

fn userinfo(a: &Account) -> UserInfo {
    UserInfo {
        sub: a.id.clone(),
        name: a.name.clone(),
        providers: a
            .links
            .iter()
            .map(|l| LinkedProvider {
                provider: l.0,
                name: l.2.clone(),
                linked_at: l.3,
                upload: false,
            })
            .collect(),
        email: a.email.clone(),
    }
}

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn form(&self) -> Vec<(String, String)> {
        ocw_auth::client::parse_form(&String::from_utf8_lossy(&self.body))
    }

    fn param(&self, name: &str) -> Option<String> {
        self.query
            .iter()
            .chain(self.form().iter())
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }
}

struct Response {
    status: u16,
    kind: &'static str,
    body: String,
    location: Option<String>,
}

fn json(status: u16, body: String) -> Response {
    Response {
        status,
        kind: "application/json",
        body,
        location: None,
    }
}

fn error(status: u16, code: &str, description: &str) -> Response {
    json(
        status,
        serde_json::to_string(&ErrorResponse::new(code, description)).unwrap_or_default(),
    )
}

fn page(body: String) -> Response {
    Response {
        status: 200,
        kind: "text/html",
        body,
        location: None,
    }
}

fn read_request(conn: &mut TcpStream) -> std::io::Result<Request> {
    conn.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut r = BufReader::new(conn);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    Ok(Request {
        method,
        path: path.to_owned(),
        query: ocw_auth::client::parse_form(query),
        headers,
        body,
    })
}

fn serve(s: &Shared, mut conn: TcpStream) -> std::io::Result<()> {
    let req = read_request(&mut conn)?;
    // A browser page on another loopback port calls it with `fetch()`
    // (the browser apps' tests, spec 14 Phase 4, 4Q): CORS for the page's
    // origin, the preflight answered.
    let r = if req.method == "OPTIONS" {
        Response {
            status: 204,
            kind: "text/plain",
            body: String::new(),
            location: None,
        }
    } else {
        route(s, &req)
    };
    // (Lost on the way: the connection ends without an answer.)
    if r.status == 0 {
        return Ok(());
    }
    let reason = match r.status {
        200 => "OK",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        412 => "Precondition Failed",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        r.status,
        r.kind,
        r.body.len()
    );
    if let Some(l) = &r.location {
        head.push_str(&format!("Location: {l}\r\n"));
    }
    if let Some(origin) = req
        .header("origin")
        .filter(|o| o.starts_with("http://127.0.0.1:") || o.starts_with("http://localhost:"))
    {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: authorization, content-type, idempotency-key, if-match\r\nAccess-Control-Expose-Headers: etag\r\n"
        ));
    }
    head.push_str("\r\n");
    conn.write_all(head.as_bytes())?;
    conn.write_all(r.body.as_bytes())?;
    conn.flush()
}

fn route(s: &Shared, req: &Request) -> Response {
    let iss = &s.issuer;
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/.well-known/openid-configuration") => {
            let d = Discovery::for_issuer(iss, Provider::EVERY.to_vec());
            json(200, serde_json::to_string(&d).unwrap_or_default())
        }
        ("GET", "/jwks") => json(200, serde_json::to_string(&s.jwks()).unwrap_or_default()),
        // The tests' view of the accounts (never in a real service): who,
        // the balance, the garage and the rider.
        ("GET", "/test/accounts") => {
            let st = s.lock();
            let list: Vec<_> = st
                .accounts
                .iter()
                .map(|a| {
                    serde_json::json!({
                        "id": a.id,
                        "name": a.name,
                        "hearts": a.hearts,
                        "garage": a.garage,
                        "rider": a.rider,
                    })
                })
                .collect();
            json(200, serde_json::Value::from(list).to_string())
        }
        ("GET", "/authorize") => authorize(s, req),
        ("POST", "/token") => token(s, req),
        ("POST", "/revoke") => {
            let mut st = s.lock();
            if let Some(t) = req.param("token")
                && let Some(f) = st.refresh.get(&t).map(|r| r.family)
            {
                st.revoked_families.push(f);
            }
            json(200, "{}".into())
        }
        ("POST", "/device_authorization") => {
            let client = req.param("client_id").unwrap_or_default();
            let device_code = random_text();
            let user_code = random_text()[..8].to_ascii_uppercase();
            s.lock().devices.insert(
                device_code.clone(),
                Device {
                    user_code: user_code.clone(),
                    client,
                    state: DeviceState::Pending,
                },
            );
            let d = DeviceAuthorization {
                device_code,
                user_code: user_code.clone(),
                verification_uri: format!("{iss}/device"),
                verification_uri_complete: Some(format!("{iss}/device?user_code={user_code}")),
                expires_in: 600,
                interval: 1,
            };
            json(200, serde_json::to_string(&d).unwrap_or_default())
        }
        ("GET", "/device") => page(format!(
            "<!doctype html><title>Sign in a device</title><form method=\"post\" action=\"{iss}/device/confirm\">\
             <input type=\"hidden\" name=\"csrf\" value=\"test-csrf\">\
             <input name=\"user_code\" value=\"{}\">\
             <button name=\"action\" value=\"google\">Google</button>\
             <button name=\"action\" value=\"strava\">Strava</button>\
             <button name=\"action\" value=\"deny\">Cancel</button></form>",
            req.param("user_code").unwrap_or_default()
        )),
        ("POST", "/device/confirm") => {
            if req.param("csrf").as_deref() != Some("test-csrf") {
                return error(400, "invalid_request", "the form is not ours");
            }
            let code = req.param("user_code").unwrap_or_default();
            let action = req.param("action").unwrap_or_default();
            let mut st = s.lock();
            let provider = Provider::parse(&action);
            let account = provider.map(|p| {
                let user = st.users[if p == Provider::Strava {
                    "strava"
                } else {
                    "google"
                }]
                .clone();
                st.sign_in(p, &user, None)
            });
            let Some(d) = st.devices.values_mut().find(|d| d.user_code == code) else {
                return error(400, "invalid_request", "unknown code");
            };
            d.state = match account {
                Some(a) => DeviceState::Approved(a),
                None => DeviceState::Denied,
            };
            page("<p>Done. You can go back to the device.</p>".into())
        }
        ("GET", "/userinfo") => with_account(s, req, |a| {
            json(200, serde_json::to_string(&userinfo(a)).unwrap_or_default())
        }),
        ("GET", "/account") => page(format!(
            "<!doctype html><title>Your account</title><p>{iss}</p>"
        )),
        ("DELETE", "/account") => {
            let Some(id) = s.bearer(req) else {
                return error(401, "invalid_token", "sign in again");
            };
            s.lock().accounts.retain(|a| a.id != id);
            json(204, String::new())
        }
        ("POST", "/account/link") => {
            let Some(id) = s.bearer(req) else {
                return error(401, "invalid_token", "sign in again");
            };
            let ticket = random_text();
            let challenge = req.param("code_challenge").unwrap_or_default();
            s.lock()
                .link_tickets
                .insert(ticket.clone(), (id, challenge));
            json(
                200,
                serde_json::to_string(&LinkTicket {
                    link_ticket: ticket,
                    expires_in: 600,
                })
                .unwrap_or_default(),
            )
        }
        ("GET", "/account/export") => with_account(s, req, |a| {
            json(
                200,
                serde_json::json!({ "account": userinfo(a), "hearts": a.hearts, "garage": a.garage })
                    .to_string(),
            )
        }),
        ("DELETE", p) if p.starts_with("/account/providers/") => {
            let Some(id) = s.bearer(req) else {
                return error(401, "invalid_token", "sign in again");
            };
            let Some(provider) = Provider::parse(&p["/account/providers/".len()..]) else {
                return error(404, "not_found", "no such provider");
            };
            let mut st = s.lock();
            let Some(a) = st.account(&id) else {
                return error(401, "invalid_token", "sign in again");
            };
            if a.links.len() < 2 {
                return error(400, "refused", "the last way to sign in is never unlinked");
            }
            a.links.retain(|l| l.0 != provider);
            json(200, serde_json::to_string(&userinfo(a)).unwrap_or_default())
        }
        ("GET", "/workshop") => with_account(s, req, |a| {
            json(200, serde_json::to_string(&workshop(a)).unwrap_or_default())
        }),
        ("POST", p) if p.starts_with("/workshop/") => workshop_action(s, req),
        ("POST", "/rides/summary") => rides(s, req),
        ("GET", "/account/rider") => with_account(s, req, |a| match &a.rider {
            Some(d) => json(200, serde_json::to_string(d).unwrap_or_default()),
            None => error(404, "not_found", "no rider yet"),
        }),
        ("PUT", "/account/rider") => put_rider(s, req),
        _ => error(404, "not_found", "not here"),
    }
}

fn with_account(s: &Shared, req: &Request, f: impl FnOnce(&mut Account) -> Response) -> Response {
    let Some(id) = s.bearer(req) else {
        return error(401, "invalid_token", "sign in again");
    };
    let mut st = s.lock();
    match st.account(&id) {
        Some(a) => f(a),
        None => error(401, "invalid_token", "sign in again"),
    }
}

fn authorize(s: &Shared, req: &Request) -> Response {
    let iss = &s.issuer;
    let get = |k: &str| req.param(k).unwrap_or_default();
    let redirect = get("redirect_uri");
    if !redirect.starts_with("http://127.0.0.1:") {
        return error(400, "invalid_request", "only loopback redirects here");
    }
    let provider = match req.param("provider") {
        None => {
            // The choice page: every way to sign in, absolute links.
            let mut links = String::new();
            for p in [Provider::Google, Provider::Strava, Provider::Password] {
                let mut q: Vec<(&str, &str)> = req
                    .query
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                q.push(("provider", p.id()));
                links.push_str(&format!(
                    "<a href=\"{iss}/authorize?{}\">{}</a>\n",
                    ocw_auth::client::form(&q),
                    p.name()
                ));
            }
            return page(format!("<!doctype html><title>Sign in</title>\n{links}"));
        }
        Some(p) => Provider::parse(&p),
    };
    let Some(provider) = provider.filter(|p| *p != Provider::Password) else {
        return page("<!doctype html><title>E-mail</title><p>The e-mail sign-in of the test issuer has no form.</p>".into());
    };
    let mut st = s.lock();
    let user = st.users[if provider == Provider::Strava {
        "strava"
    } else {
        "google"
    }]
    .clone();
    let link = req
        .param("link_ticket")
        .and_then(|t| st.link_tickets.remove(&t))
        .filter(|(_, ch)| *ch == get("code_challenge"))
        .map(|(a, _)| a);
    let account = st.sign_in(provider, &user, link.as_deref());
    let code = random_text();
    st.codes.insert(
        code.clone(),
        Code {
            account,
            client: get("client_id"),
            redirect_uri: redirect.clone(),
            challenge: get("code_challenge"),
            nonce: req.param("nonce"),
        },
    );
    let q = ocw_auth::client::form(&[("code", &code), ("state", &get("state")), ("iss", iss)]);
    Response {
        status: 302,
        kind: "text/plain",
        body: String::new(),
        location: Some(format!("{redirect}?{q}")),
    }
}

fn token(s: &Shared, req: &Request) -> Response {
    let get = |k: &str| req.param(k).unwrap_or_default();
    let client = get("client_id");
    let mut st = s.lock();
    let gone = || error(400, "invalid_grant", "the sign-in is gone: sign in again");
    match get("grant_type").as_str() {
        "authorization_code" => {
            let Some(c) = st.codes.remove(&get("code")) else {
                return gone();
            };
            if c.client != client
                || c.redirect_uri != get("redirect_uri")
                || !ocw_auth::pkce::matches(&get("code_verifier"), &c.challenge)
            {
                return gone();
            }
            json(200, s.tokens(&mut st, &c.account, &client, c.nonce))
        }
        "refresh_token" => {
            let t = get("refresh_token");
            let Some(r) = st.refresh.get(&t) else {
                return gone();
            };
            let (family, account, used) = (r.family, r.account.clone(), r.used);
            if r.client != client {
                return gone();
            }
            if used {
                // Reuse: the whole family ends.
                st.revoked_families.push(family);
                return gone();
            }
            if st.revoked_families.contains(&family) {
                return gone();
            }
            if let Some(r) = st.refresh.get_mut(&t) {
                r.used = true;
            }
            json(200, s.tokens(&mut st, &account, &client, None))
        }
        ocw_auth::oidc::GRANT_DEVICE_CODE => {
            let Some(d) = st.devices.get(&get("device_code")) else {
                return error(400, "expired_token", "the code expired");
            };
            if d.client != client {
                return gone();
            }
            match &d.state {
                DeviceState::Pending => error(400, "authorization_pending", "waiting"),
                DeviceState::Denied => error(400, "access_denied", "cancelled"),
                DeviceState::Approved(a) => {
                    let a = a.clone();
                    st.devices.remove(&get("device_code"));
                    json(200, s.tokens(&mut st, &a, &client, None))
                }
            }
        }
        ocw_auth::oidc::GRANT_SIGNIN_CODE => {
            let code: String = get("code")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_uppercase();
            let ok = match st.signin_codes.get_mut(&code) {
                Some((account, kind, used)) if !*used => {
                    *used = true;
                    let fits = match kind {
                        AppKind::Device => [
                            ocw_auth::CLIENT_WEB,
                            ocw_auth::CLIENT_DESKTOP,
                            ocw_auth::CLIENT_KIOSK,
                        ]
                        .contains(&client.as_str()),
                        AppKind::Desktop => client == ocw_auth::CLIENT_DESKTOP,
                        AppKind::Web => client == ocw_auth::CLIENT_WEB,
                    };
                    fits.then(|| account.clone())
                }
                _ => None,
            };
            match ok {
                Some(a) => json(200, s.tokens(&mut st, &a, &client, None)),
                None => error(
                    400,
                    "invalid_grant",
                    "This sign-in code was used already or has expired.",
                ),
            }
        }
        _ => error(400, "unsupported_grant_type", "not here"),
    }
}

fn workshop(a: &Account) -> WorkshopState {
    WorkshopState {
        account: a.id.clone(),
        hearts: a.hearts,
        garage: a.garage.clone(),
        ledger: a.ledger.iter().rev().cloned().collect(),
        at: now_s(),
    }
}

fn api_error(code: &str, description: String) -> Response {
    json(
        400,
        serde_json::to_string(&ApiError {
            error: code.into(),
            error_description: Some(description),
        })
        .unwrap_or_default(),
    )
}

fn book(a: &mut Account, delta: i64, reason: Reason, reference: &str) {
    a.hearts += delta;
    a.ledger.push(LedgerEntry {
        at: now_s(),
        delta,
        reason,
        reference: reference.into(),
    });
}

fn today() -> String {
    let days = now_s().div_euclid(86_400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn workshop_action(s: &Shared, req: &Request) -> Response {
    let Ok(action) = serde_json::from_slice::<Action>(&req.body) else {
        return api_error("bad_request", "not an action".into());
    };
    let key = req.header("idempotency-key").unwrap_or_default().to_owned();
    let fault = {
        let mut st = s.lock();
        st.keys.push(key.clone());
        st.faults.pop_front()
    };
    let lost = || Response {
        status: 0,
        ..json(200, String::new())
    };
    match &fault {
        Some(Fault::RequestLost) => return lost(),
        Some(Fault::Expired) => return error(401, "invalid_token", "sign in again"),
        Some(Fault::Refused(why)) => return api_error("refused", why.clone()),
        _ => {}
    }
    let r = with_account(s, req, |a| {
        if let Some(done) = a.answers.get(&key) {
            return json(200, done.clone());
        }
        let r = apply(a, &action);
        match r {
            Ok(answer) => {
                let text = serde_json::to_string(&answer).unwrap_or_default();
                if !key.is_empty() {
                    a.answers.insert(key, text.clone());
                }
                json(200, text)
            }
            Err((code, d)) => api_error(code, d),
        }
    });
    match fault {
        Some(Fault::AnswerLost) => lost(),
        Some(Fault::Slow(ms)) => {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            r
        }
        _ => r,
    }
}

/// The slot of a bike's frame.
const FRAME: &str = "frame";

/// What the test issuer takes for each repaired part (hearts).
pub const REPAIR: u32 = 20;

/// The test issuer's workshop rules: buy a part (at the catalogue's
/// price, a kit item worn at once), sell an item (its price back), choose
/// the bike, paint, sell a bike, fit an item; a repair costs [`REPAIR`] a
/// part.
fn apply(a: &mut Account, action: &Action) -> Result<ActionAnswer, (&'static str, String)> {
    let cat = ocw_assets::shipped::catalogue();
    let mut answer = ActionAnswer {
        message: String::new(),
        hearts: 0,
        garage: a.garage.clone(),
        item: None,
        bike: None,
        paid: 0,
        refund: 0,
        fitted: Vec::new(),
    };
    match action {
        Action::BuyPart { bike, part } => {
            let p = cat
                .get(part)
                .ok_or(("not_found", format!("no part {part}")))?;
            // A free kit item (spec 4C *Free kit items*) is taken for 0.
            if p.hearts == 0 && !(p.free && p.slot.is_kit()) {
                return Err(("refused", format!("{} is a base part", p.name)));
            }
            if p.slot.id() == FRAME {
                return Err((
                    "refused",
                    format!("{} is a frameset: buy it as a new bike", p.name),
                ));
            }
            let price = i64::from(p.hearts);
            if a.hearts < price {
                return Err((
                    "insufficient_hearts",
                    format!(
                        "{} costs {}; the balance is {} ({} more needed)",
                        p.name,
                        ocw_core::hearts::format(price),
                        ocw_core::hearts::format(a.hearts),
                        ocw_core::hearts::format(price - a.hearts)
                    ),
                ));
            }
            let g = &mut a.garage;
            let id = g.next_item;
            g.next_item += 1;
            g.items.push(ocw_account_api::workshop::Item {
                id,
                part: p.id.clone(),
                paid: p.hearts,
                bought: today(),
                ridden_m: 0.0,
                with: None,
            });
            if p.slot.is_kit() {
                g.kit.insert(p.slot.id().into(), id);
            } else if let Some(b) = g.bike_mut(bike) {
                b.parts.insert(p.slot.id().into(), id);
            }
            if price > 0 {
                book(a, -price, Reason::Purchase, &p.id);
            }
            answer.message = format!(
                "Bought the {} for {}",
                p.name,
                ocw_core::hearts::format(price)
            );
            answer.item = Some(id);
            answer.paid = p.hearts;
        }
        Action::BuyBike { frame, with } => {
            let f = cat
                .get(frame)
                .ok_or(("not_found", format!("no frame {frame}")))?;
            let Some(profile) = f.profile else {
                return Err(("refused", format!("{} is no frameset", f.name)));
            };
            let parts: Vec<_> = with.iter().filter_map(|w| cat.get(w)).collect();
            let price =
                i64::from(f.hearts) + parts.iter().map(|p| i64::from(p.hearts)).sum::<i64>();
            if a.hearts < price {
                return Err((
                    "insufficient_hearts",
                    format!(
                        "{} costs {}; the balance is {} ({} more needed)",
                        f.name,
                        ocw_core::hearts::format(price),
                        ocw_core::hearts::format(a.hearts),
                        ocw_core::hearts::format(price - a.hearts)
                    ),
                ));
            }
            let g = &mut a.garage;
            let id = (1..)
                .map(|n| format!("{}-{n}", profile.id()))
                .find(|id| g.bike(id).is_none())
                .unwrap_or_default();
            let mut bike = ocw_account_api::workshop::Bike::starter_of(profile);
            bike.id = id.clone();
            bike.starter = false;
            for p in std::iter::once(f).chain(parts) {
                let item = g.next_item;
                g.next_item += 1;
                g.items.push(ocw_account_api::workshop::Item {
                    id: item,
                    part: p.id.clone(),
                    paid: p.hearts,
                    bought: today(),
                    ridden_m: 0.0,
                    with: None,
                });
                bike.parts.insert(p.slot.id().into(), item);
            }
            g.bikes.push(bike);
            book(a, -price, Reason::Purchase, &f.id);
            answer.message = format!(
                "Bought the {} for {}",
                f.name,
                ocw_core::hearts::format(price)
            );
            answer.bike = Some(id);
            answer.paid = price as u32;
        }
        Action::Sell { item } => {
            let g = &mut a.garage;
            let Some(i) = g.items.iter().position(|i| i.id == *item) else {
                return Err(("not_found", "no such item".into()));
            };
            // (The real service's rules: a frame is its bike.)
            if (g.bikes.iter()).any(|b| b.parts.get(FRAME) == Some(item)) {
                return Err((
                    "refused",
                    format!("item {item} is the frame of a bike: sell the bike"),
                ));
            }
            let it = g.items.remove(i);
            g.kit.retain(|_, v| *v != it.id);
            for b in &mut g.bikes {
                b.parts.retain(|_, v| *v != it.id);
            }
            let refund = it.refund();
            book(a, i64::from(refund), Reason::Sale, &it.part);
            answer.message = format!("Sold for {}", ocw_core::hearts::format(refund.into()));
            answer.refund = refund;
        }
        Action::Select { bike } => {
            if a.garage.bike(bike).is_none() {
                return Err(("not_found", "no such bike".into()));
            }
            a.garage.active = bike.clone();
            answer.message = "On the stand".into();
        }
        Action::Paint { bike, colour } => {
            let b = a
                .garage
                .bike_mut(bike)
                .ok_or(("not_found", "no such bike".to_owned()))?;
            b.paint = colour.clone();
            answer.message = "Painted".into();
        }
        Action::Repair { bike, part } => {
            let hearts = a.hearts;
            let b = a
                .garage
                .bike_mut(bike)
                .ok_or(("not_found", "no such bike".to_owned()))?;
            let before = b.condition.len();
            let mut left = b.condition.clone();
            left.retain(|p, _| part.as_ref().is_some_and(|x| x != p));
            let n = before - left.len();
            if n == 0 {
                return Err(("refused", format!("{bike} needs no repair")));
            }
            let price = i64::from(REPAIR) * n as i64;
            if hearts < price {
                return Err(("insufficient_hearts", "not enough hearts".into()));
            }
            b.condition = left;
            book(a, -price, Reason::Repair, bike);
            answer.message = "Repaired".into();
            answer.paid = price as u32;
        }
        Action::SellBike { bike } => {
            let g = &mut a.garage;
            let Some(at) = g.bikes.iter().position(|b| b.id == *bike && !b.starter) else {
                return Err(("not_found", "no such bike".into()));
            };
            let b = g.bikes.remove(at);
            if g.active == b.id {
                g.active = g.bikes[0].id.clone();
            }
            let on: Vec<u32> = b.parts.values().copied().collect();
            let refund = (g.items.iter())
                .filter(|i| on.contains(&i.id))
                .map(|i| i.refund())
                .sum::<u32>();
            g.items.retain(|i| !on.contains(&i.id));
            book(a, i64::from(refund), Reason::Sale, bike);
            answer.message = "Sold".into();
            answer.refund = refund;
        }
        Action::Equip { bike, item } => {
            let g = &mut a.garage;
            let slot = (g.items.iter().find(|i| i.id == *item))
                .and_then(|i| cat.get(&i.part))
                .map(|p| p.slot.id().to_string())
                .ok_or(("not_found", "no such item".to_owned()))?;
            if slot == FRAME {
                return Err(("refused", "a frameset is a bike of its own".into()));
            }
            for b in &mut g.bikes {
                b.parts.retain(|_, v| v != item);
            }
            let b = g
                .bike_mut(bike)
                .ok_or(("not_found", "no such bike".to_owned()))?;
            b.parts.insert(slot, *item);
            answer.message = "Fitted".into();
        }
        Action::Damage { .. } => answer.message = "Kept".into(),
        other => {
            return Err(("refused", format!("the test issuer does not do {other:?}")));
        }
    }
    answer.hearts = a.hearts;
    answer.garage = a.garage.clone();
    Ok(answer)
}

fn rides(s: &Shared, req: &Request) -> Response {
    let Ok(sum) = serde_json::from_slice::<RideSummary>(&req.body) else {
        return api_error("bad_request", "not a ride summary".into());
    };
    with_account(s, req, |a| {
        if let Some(first) = a.rides.get(&sum.ride_id) {
            let mut again = first.clone();
            again.repeated = true;
            return json(200, serde_json::to_string(&again).unwrap_or_default());
        }
        let hearts = ocw_core::hearts::earned(sum.work_j, sum.climb_m);
        book(a, i64::from(hearts), Reason::Ride, &sum.ride_id);
        let answer = RideAnswer {
            ride_id: sum.ride_id.clone(),
            status: RideStatus::Credited,
            hearts,
            reasons: Vec::new(),
            balance: a.hearts,
            repeated: false,
        };
        a.rides.insert(sum.ride_id.clone(), answer.clone());
        json(200, serde_json::to_string(&answer).unwrap_or_default())
    })
}

fn put_rider(s: &Shared, req: &Request) -> Response {
    let Ok(mut doc) = serde_json::from_slice::<ocw_account_api::rider::RiderDoc>(&req.body) else {
        return api_error("bad_request", "not a rider".into());
    };
    let based = req
        .header("if-match")
        .and_then(ocw_account_api::rider::parse_if_match);
    with_account(s, req, |a| {
        let current = a.rider.as_ref().map_or(0, |d| d.revision);
        if let (Some(b), Some(kept)) = (based, &a.rider)
            && b != current
        {
            return json(
                412,
                serde_json::to_string(&ocw_account_api::rider::Stale {
                    error: "stale".into(),
                    error_description: "another device saved in between".into(),
                    rider: kept.clone(),
                })
                .unwrap_or_default(),
            );
        }
        doc.revision = current + 1;
        doc.updated_at = now_s();
        a.name = doc.name.clone();
        a.rider = Some(doc.clone());
        json(200, serde_json::to_string(&doc).unwrap_or_default())
    })
}

/// A page as the test browser got it.
#[derive(Debug, Clone)]
pub struct Page {
    pub status: u16,
    pub body: String,
}

/// The tests' "browser": follows redirects (also to an app's loopback
/// redirect), submits forms.
pub struct TestBrowser {
    agent: ureq::Agent,
}

impl Default for TestBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl TestBrowser {
    pub fn new() -> Self {
        Self {
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(20)))
                .build()
                .into(),
        }
    }

    fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Page, String> {
        let mut r = r.map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let body = r.body_mut().read_to_string().unwrap_or_default();
        Ok(Page { status, body })
    }

    /// `GET url`, following redirects.
    pub fn open(&self, url: &str) -> Result<Page, String> {
        Self::read(self.agent.get(url).call())
    }

    /// A form `POST`.
    pub fn submit(&self, url: &str, pairs: &[(&str, &str)]) -> Result<Page, String> {
        Self::read(
            self.agent
                .post(url)
                .header("content-type", "application/x-www-form-urlencoded")
                .send(ocw_auth::client::form(pairs)),
        )
    }

    /// The first link (`href`) whose URL or text contains `needle`.
    pub fn link_containing(body: &str, needle: &str) -> Option<String> {
        body.split("<a href=\"").skip(1).find_map(|rest| {
            let (href, after) = rest.split_once('"')?;
            let text = after.split("</a>").next().unwrap_or("");
            (href.contains(needle) || text.to_ascii_lowercase().contains(needle))
                .then(|| href.replace("&amp;", "&"))
        })
    }

    /// The value of the input named `name`.
    pub fn field(body: &str, name: &str) -> Option<String> {
        let at = body.find(&format!("name=\"{name}\""))?;
        let rest = &body[at..];
        let v = rest.split("value=\"").nth(1)?;
        Some(v.split('"').next()?.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Discovery names this issuer; the choice page links every provider.
    #[test]
    fn discovery_and_the_choice_page() {
        let i = TestIssuer::start().unwrap();
        let b = TestBrowser::new();
        let d = b
            .open(&format!("{}/.well-known/openid-configuration", i.issuer))
            .unwrap();
        let d: Discovery = serde_json::from_str(&d.body).unwrap();
        assert_eq!(d.issuer, i.issuer);
        let page = b
            .open(&format!(
                "{}/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcallback&state=x",
                i.issuer
            ))
            .unwrap();
        let google = TestBrowser::link_containing(&page.body, "google").unwrap();
        assert!(google.starts_with(&format!("{}/authorize?", i.issuer)));
        assert!(google.contains("provider=google"));
    }

    /// A signed-in account's purchase costs the catalogue's price; too
    /// expensive is refused with what is missing.
    #[test]
    fn purchases_cost_the_catalogue_price() {
        let mut st = State::default();
        let user = FakeUser {
            subject: "g-1".into(),
            name: "Ada Rider".into(),
            email: None,
        };
        let id = st.sign_in(Provider::Google, &user, None);
        let a = st.account(&id).unwrap();
        let price = i64::from(
            ocw_assets::shipped::catalogue()
                .get("computer.top")
                .unwrap()
                .hearts,
        );
        let r = apply(
            a,
            &Action::BuyPart {
                bike: "folding".into(),
                part: "computer.top".into(),
            },
        )
        .unwrap();
        assert_eq!(r.hearts, ocw_account_api::START_HEARTS - price);
        let e = apply(
            a,
            &Action::BuyPart {
                bike: "folding".into(),
                part: "frame.tt.top".into(),
            },
        )
        .unwrap_err();
        assert!(e.1.contains("buy it as a new bike"), "{e:?}");
        let new = |frame: &str| Action::BuyBike {
            frame: frame.into(),
            with: vec![],
        };
        let e = apply(a, &new("frame.tt.top")).unwrap_err();
        assert!(e.1.contains("more needed"), "{e:?}");
        // The frame of a bought bike is the bike, as in the real service.
        a.hearts = 9000;
        let bike = apply(a, &new("frame.road.upper")).unwrap().bike.unwrap();
        let of = a.garage.bikes.iter().find(|b| b.id == bike).unwrap();
        let item = *of.parts.get(FRAME).expect("its frame");
        let e = apply(a, &Action::Sell { item }).unwrap_err();
        assert!(e.1.contains("sell the bike"), "{e:?}");
        let to = Action::Equip {
            bike: "road".into(),
            item,
        };
        assert!(apply(a, &to).is_err());
        let left = a.hearts;
        apply(a, &Action::SellBike { bike }).unwrap();
        assert!(a.hearts > left && a.garage.item(item).is_none());
    }
}
