//! The sign-in broker (spec §9.1), transport-free: the axum routes in
//! [`crate::routes`] only translate HTTP to these calls.
//!
//! - **authorize**: an app's request (exact redirect URI or a loopback one,
//!   PKCE S256, `state`, `nonce`) → the provider's sign-in (our own `state`,
//!   `nonce` and PKCE towards it) → the callback creates or finds the OCW
//!   account → a one-time code (60 s, bound to client, redirect URI and
//!   challenge) back to the app, with `iss` (RFC 9207).
//! - **token**: code + verifier → access token (JWT, 10 min), ID token,
//!   refresh token (rotating; a reused one revokes its whole family; a
//!   reused code revokes what it gave); refresh; the device code grant.
//! - **device** (RFC 8628): `device_authorization`, the code page,
//!   pending / slow down / approved / denied / expired.
//! - **account**: userinfo, link tickets (linking another provider is a
//!   normal sign-in bound to the app's PKCE challenge, committed only when
//!   the app redeems the code), unlink (never the last sign-in), export
//!   and deletion with the hooks of the other modules (spec §12).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use ocw_auth::jwt::{AccessClaims, IdClaims, Jwks, TYP_ACCESS, TYP_ID, sign};
use ocw_auth::oidc::{
    DeviceAuthorization, Discovery, ErrorResponse, GRANT_DEVICE_CODE, LinkTicket, LinkedProvider,
    TokenResponse, UserInfo,
};
use ocw_auth::{Provider, Verifier, pkce, token_hash};

use crate::config::{ClientConfig, Config, StorageKind};
use crate::email_store::{EmailStore, MemEmail};
use crate::keys::KeyRing;
use crate::limits::RateLimiter;
use crate::providers::{Google, ProviderIdentity, StartRequest, Strava, Upstream};
use crate::secrets::SecretBox;
use crate::store::{Account, Identity, MemStore, RefreshRecord, Store, StoreError};
use crate::web::{MemSessions, SessionStore};
use crate::workshop::WorkshopHooks;
use crate::workshop::store::{MemWorkshop, WorkshopStore};
use crate::{AccountHooks, Clock, random_token};
use ocw_world::manifest::{Hex, RootKey, TrustStore};

/// An OAuth error answer: HTTP status and body.
pub type OAuthError = (u16, ErrorResponse);

fn err(status: u16, error: &str, description: impl Into<String>) -> OAuthError {
    (status, ErrorResponse::new(error, description))
}

fn invalid_grant(d: &str) -> OAuthError {
    err(400, "invalid_grant", d)
}

/// The user-code alphabet (RFC 8628 §6.1: no vowels, no look-alikes).
const USER_CODE_CHARS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// A validated authorization request of an app.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct AppRequest {
    pub(crate) client_id: String,
    pub(crate) redirect_uri: String,
    pub(crate) state: String,
    pub(crate) nonce: Option<String>,
    pub(crate) challenge: String,
    pub(crate) scope: String,
    /// Linking a provider to this account.
    pub(crate) link: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Target {
    App(AppRequest),
    /// A device code being confirmed (its hash).
    Device(String),
}

/// A sign-in at a provider in progress (by our `state` towards it).
struct PendingProvider {
    provider: Provider,
    target: Target,
    nonce: String,
    verifier: String,
    created: i64,
}

struct AuthCode {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    nonce: Option<String>,
    account: String,
    scope: String,
    auth_time: i64,
    created: i64,
    /// A link to commit on redemption.
    link: Option<ProviderIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DeviceStatus {
    Pending,
    Approved { account: String, auth_time: i64 },
    Denied,
}

struct DeviceGrant {
    client_id: String,
    scope: String,
    user_code: String,
    expires_at: i64,
    interval: i64,
    last_poll: Option<i64>,
    status: DeviceStatus,
}

struct TicketRec {
    account: String,
    client_id: String,
    challenge: String,
    expires_at: i64,
}

#[derive(Default)]
pub(crate) struct Ephemeral {
    logins: HashMap<String, PendingProvider>,
    codes: HashMap<String, AuthCode>,
    /// Redeemed codes → the refresh family they started (reuse revokes it).
    redeemed: HashMap<String, (String, i64)>,
    devices: HashMap<String, DeviceGrant>,
    user_codes: HashMap<String, String>,
    tickets: HashMap<String, TicketRec>,
    /// The e-mail forms' sign-ins in progress (9.2 H5): the `req` field of
    /// the sign-in, sign-up and device pages → what it signs in, and when.
    pub(crate) forms: HashMap<String, (Target, i64)>,
    /// The account page's sign-ins in progress (9.2 H6), by their `state`.
    pub(crate) web_logins: HashMap<String, crate::web::WebLogin>,
    /// The account page's one-time sign-in codes (spec 9.2), by hash.
    signin_codes: HashMap<String, crate::signin_code::SigninCode>,
}

impl Ephemeral {
    fn purge(&mut self, now: i64, cfg: &Config) {
        let t = &cfg.tokens;
        self.logins.retain(|_, p| now - p.created < t.login_s);
        self.codes.retain(|_, c| now - c.created < t.code_s);
        self.redeemed.retain(|_, (_, at)| now - *at < 3600);
        self.devices.retain(|_, d| now < d.expires_at + 60);
        let devices = &self.devices;
        self.user_codes.retain(|_, h| devices.contains_key(h));
        self.tickets.retain(|_, k| now < k.expires_at);
        self.forms.retain(|_, (_, at)| now - *at < t.login_s);
        self.web_logins.retain(|_, l| now - l.created < t.login_s);
        self.signin_codes
            .retain(|_, c| now - c.created < crate::signin_code::CODE_S);
    }
}

/// What `/authorize` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Authorize {
    /// Show the provider choice: links to these URLs, and the e-mail form
    /// (its `req` id) when e-mail accounts are on. `req` is the sign-in's
    /// form id either way ("Continue as …" with a web session, 9.2 H6);
    /// `fresh`: the app asked for a new sign-in (`prompt=login`), so no
    /// "Continue as …".
    Choose {
        client: String,
        links: Vec<(Provider, String)>,
        form: Option<String>,
        req: String,
        fresh: bool,
    },
    /// Show only the e-mail sign-in form (`provider=password`).
    Password {
        client: String,
        form: String,
        fresh: bool,
    },
    /// Redirect the browser (to the provider, or back to the app with an
    /// error).
    Redirect(String),
    /// A request we cannot redirect back (unknown client, bad redirect
    /// URI): an error page, never a redirect (RFC 6749 §4.1.2.1).
    Page(String),
}

/// What a provider's callback answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callback {
    Redirect(String),
    /// A page with a title and text (the device flow's end, errors).
    Page {
        title: String,
        text: String,
    },
}

pub struct AuthService {
    cfg: Config,
    clients: Vec<ClientConfig>,
    store: Arc<dyn Store>,
    keys: KeyRing,
    upstreams: Vec<Arc<dyn Upstream>>,
    /// Configured providers still on placeholders (shown as not
    /// available; spec 9.2 H2).
    unavailable: Vec<Provider>,
    eph: Mutex<Ephemeral>,
    pub(crate) limiter: RateLimiter,
    secrets: SecretBox,
    hooks: RwLock<Vec<Arc<dyn AccountHooks>>>,
    clock: Clock,
    /// The workshop and hearts (4O): PostgreSQL with `storage.kind =
    /// "postgres"`, else in memory.
    workshop: Arc<dyn WorkshopStore>,
    /// The accounts' riders (4O W5b).
    riders: Arc<dyn crate::riders::RiderStore>,
    /// The riders' portraits (spec 9.2.1 P4): the store, the render queue,
    /// the worker's token.
    portraits: crate::portraits::Portraits,
    /// The photo walls' thumbnails (spec 14 Phase 4, 4P, Q41).
    wall: Arc<dyn crate::wall::WallStore>,
    /// The roots whose servers credit hearts directly (Q19 (a)).
    hearts_trust: TrustStore,
    /// The e-mail accounts' passwords, links and the mail outbox (9.2
    /// H4 / H5): PostgreSQL with `storage.kind = "postgres"`.
    pub(crate) email: Arc<dyn crate::email_store::EmailStore>,
    /// The account page's web sessions (9.2 H6): PostgreSQL with
    /// `storage.kind = "postgres"`.
    pub(crate) sessions: Arc<dyn SessionStore>,
    pub(crate) hasher: crate::password::Hasher,
    /// Where the outbox's mails go (`None`: no `[mail]`, no e-mail
    /// accounts).
    pub(crate) mailer: Option<Mailer>,
    /// Sign-ups, sign-ins and resets per client address; mails per address.
    pub(crate) windows: crate::limits::Windows,
    /// Signs the forms' times (a random key per start).
    pub(crate) form_key: [u8; 32],
    /// The account page's *Download OCW*: `releases/latest.json`, cached
    /// (9.2 H6).
    pub(crate) downloads: crate::downloads::Downloads,
}

/// The configured mail sender.
pub(crate) struct Mailer {
    pub(crate) from: lettre::message::Mailbox,
    pub(crate) sender: Box<dyn crate::mail::Sender>,
    /// Wakes the mailer task when a mail is written.
    pub(crate) wake: tokio::sync::Notify,
}

/// The roots and revoked keys of `[hearts]`.
pub fn hearts_trust(cfg: &crate::config::HeartsConfig) -> Result<TrustStore, String> {
    let mut roots = Vec::new();
    for path in &cfg.roots {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        roots.push(RootKey::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    let mut trust = TrustStore::new(roots);
    for id in &cfg.revoked {
        trust
            .revoked
            .push(Hex::<8>::parse(id).map_err(|e| format!("hearts.revoked {id}: {e}"))?);
    }
    Ok(trust)
}

fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl AuthService {
    /// The service of `cfg` on the system clock.
    pub fn new(cfg: Config) -> Result<Self, String> {
        Self::with_clock(cfg, Arc::new(now_s))
    }

    pub fn with_clock(cfg: Config, clock: Clock) -> Result<Self, String> {
        cfg.validate()?;
        let now = clock();
        let rotate_s = cfg.keys.rotate_days.max(1) * 86_400;
        let grace_s = cfg.tokens.access_s.max(cfg.tokens.id_s) + 300;
        let keys = match &cfg.keys.dir {
            Some(dir) => KeyRing::open(dir.clone(), now, rotate_s, grace_s)?,
            None => KeyRing::memory(now, rotate_s, grace_s),
        };
        type Stores = (
            Arc<dyn Store>,
            Arc<dyn WorkshopStore>,
            Arc<dyn crate::riders::RiderStore>,
            Arc<dyn EmailStore>,
            Arc<dyn SessionStore>,
            Arc<dyn crate::portraits::PortraitStore>,
            Arc<dyn crate::wall::WallStore>,
        );
        let (store, workshop, riders, email, sessions, portraits, wall): Stores =
            match cfg.storage.kind {
                StorageKind::Memory => (
                    Arc::new(MemStore::memory()),
                    Arc::new(MemWorkshop::new()),
                    Arc::new(crate::riders::MemRiders::default()),
                    Arc::new(MemEmail::default()),
                    Arc::new(MemSessions::default()),
                    Arc::new(crate::portraits::MemPortraits::default()),
                    Arc::new(crate::wall::MemWall::default()),
                ),
                StorageKind::File => (
                    Arc::new(
                        MemStore::open(cfg.storage.path.clone().expect("validated"))
                            .map_err(|e| e.to_string())?,
                    ),
                    Arc::new(MemWorkshop::new()),
                    Arc::new(crate::riders::MemRiders::default()),
                    Arc::new(MemEmail::default()),
                    Arc::new(MemSessions::default()),
                    Arc::new(crate::portraits::MemPortraits::default()),
                    Arc::new(crate::wall::MemWall::default()),
                ),
                #[cfg(feature = "postgres")]
                StorageKind::Postgres => {
                    let pg = Arc::new(crate::pg::PgStore::connect(
                        &cfg.storage.database_url()?,
                        cfg.storage.max_connections.unwrap_or(8),
                    )?);
                    (
                        pg.clone(),
                        pg.clone(),
                        pg.clone(),
                        pg.clone(),
                        pg.clone(),
                        pg.clone(),
                        pg,
                    )
                }
                #[cfg(not(feature = "postgres"))]
                StorageKind::Postgres => {
                    return Err("this build has no PostgreSQL storage (feature `postgres`)".into());
                }
            };
        let hearts_trust = hearts_trust(&cfg.hearts)?;
        let secrets = match &cfg.storage.secrets_key {
            Some(p) => SecretBox::open(p)?,
            None => SecretBox::ephemeral(),
        };
        // A provider still on its placeholders (not registered yet, its
        // secret not set) is listed as unavailable, not used (spec 9.2 H2).
        let mut upstreams: Vec<Arc<dyn Upstream>> = Vec::new();
        let mut unavailable = Vec::new();
        if let Some(g) = &cfg.google {
            match g.not_ready() {
                None => upstreams.push(Arc::new(Google::new(g.resolved(), &cfg.issuer))),
                Some(why) => {
                    tracing::warn!(%why, "Google sign-in not available yet");
                    unavailable.push(Provider::Google);
                }
            }
        }
        if let Some(s) = &cfg.strava {
            match s.not_ready() {
                None => upstreams.push(Arc::new(Strava::new(s.resolved(), &cfg.issuer))),
                Some(why) => {
                    tracing::warn!(%why, "Strava sign-in not available yet");
                    unavailable.push(Provider::Strava);
                }
            }
        }
        let mailer = match &cfg.mail {
            Some(m) => Some(Mailer {
                from: m.from.parse().map_err(|_| "mail.from".to_owned())?,
                sender: crate::mail::sender(m)?,
                wake: tokio::sync::Notify::new(),
            }),
            None => None,
        };
        Ok(Self {
            clients: cfg.clients(),
            limiter: RateLimiter::new(cfg.rate_limit.per_minute),
            store,
            keys,
            upstreams,
            unavailable,
            eph: Mutex::new(Ephemeral::default()),
            secrets,
            hooks: RwLock::new(Self::builtin_hooks(
                &workshop, &riders, &email, &sessions, &portraits, &wall,
            )),
            wall,
            portraits: crate::portraits::Portraits::new(portraits, &cfg.portraits),
            clock,
            workshop,
            riders,
            hearts_trust,
            email,
            sessions,
            hasher: crate::password::Hasher::new(&cfg.password)?,
            mailer,
            windows: crate::limits::Windows::default(),
            form_key: crate::random_bytes::<32>(),
            downloads: crate::downloads::Downloads::new(cfg.downloads.clone()),
            cfg,
        })
    }

    fn builtin_hooks(
        workshop: &Arc<dyn WorkshopStore>,
        riders: &Arc<dyn crate::riders::RiderStore>,
        email: &Arc<dyn EmailStore>,
        sessions: &Arc<dyn SessionStore>,
        portraits: &Arc<dyn crate::portraits::PortraitStore>,
        wall: &Arc<dyn crate::wall::WallStore>,
    ) -> Vec<Arc<dyn AccountHooks>> {
        vec![
            Arc::new(WorkshopHooks {
                store: workshop.clone(),
            }) as Arc<dyn AccountHooks>,
            Arc::new(crate::riders::RiderHooks {
                store: riders.clone(),
            }),
            Arc::new(crate::email::EmailHooks {
                store: email.clone(),
            }),
            Arc::new(crate::web::SessionHooks {
                store: sessions.clone(),
            }),
            Arc::new(crate::portraits::PortraitHooks {
                store: portraits.clone(),
            }),
            Arc::new(crate::wall::WallHooks {
                store: wall.clone(),
            }),
        ]
    }

    fn reset_hooks(&mut self) {
        self.hooks = RwLock::new(Self::builtin_hooks(
            &self.workshop,
            &self.riders,
            &self.email,
            &self.sessions,
            self.portraits.store(),
            &self.wall,
        ));
    }

    /// The photo walls' thumbnails (spec 14 Phase 4, 4P, Q41).
    pub fn wall_store(&self) -> &Arc<dyn crate::wall::WallStore> {
        &self.wall
    }

    /// Uses another photo wall store (tests: PostgreSQL's).
    pub fn with_wall_store(mut self, wall: Arc<dyn crate::wall::WallStore>) -> Self {
        self.wall = wall;
        self.reset_hooks();
        self
    }

    /// Uses another web session store (tests: PostgreSQL's).
    pub fn with_session_store(mut self, sessions: Arc<dyn SessionStore>) -> Self {
        self.sessions = sessions;
        self.reset_hooks();
        self
    }

    /// The account page's web sessions (9.2 H6).
    pub fn session_store(&self) -> &Arc<dyn SessionStore> {
        &self.sessions
    }

    /// Uses another store (tests).
    pub fn with_store(mut self, store: Arc<dyn Store>) -> Self {
        self.store = store;
        self
    }

    /// Uses another e-mail store (tests: PostgreSQL's).
    pub fn with_email_store(mut self, email: Arc<dyn EmailStore>) -> Self {
        self.email = email;
        self.reset_hooks();
        self
    }

    /// Uses another rider store (tests: PostgreSQL's).
    pub fn with_rider_store(mut self, riders: Arc<dyn crate::riders::RiderStore>) -> Self {
        self.riders = riders;
        self.reset_hooks();
        self
    }

    /// The e-mail accounts' store (tests, monitoring).
    pub fn email_store(&self) -> &Arc<dyn EmailStore> {
        &self.email
    }

    /// Uses another workshop store (tests).
    pub fn with_workshop_store(mut self, workshop: Arc<dyn WorkshopStore>) -> Self {
        self.workshop = workshop;
        self.reset_hooks();
        self
    }

    /// The accounts' riders (4O W5b).
    pub fn rider_store(&self) -> &Arc<dyn crate::riders::RiderStore> {
        &self.riders
    }

    /// The riders' portraits (spec 9.2.1 P4).
    pub fn portraits(&self) -> &crate::portraits::Portraits {
        &self.portraits
    }

    /// A portrait worker with this token (tests; the server reads it from
    /// `portraits.worker_token_env`).
    pub fn with_portrait_worker(mut self, token: &str) -> Self {
        let store = self.portraits.store().clone();
        self.portraits = crate::portraits::Portraits::with_token(
            store,
            &self.cfg.portraits,
            Some(token.to_owned()),
        );
        self
    }

    /// Uses another portrait store (tests: PostgreSQL's) and `cfg` (the
    /// worker's token).
    pub fn with_portrait_store(
        mut self,
        store: Arc<dyn crate::portraits::PortraitStore>,
        cfg: &crate::config::PortraitsConfig,
    ) -> Self {
        self.portraits = crate::portraits::Portraits::new(store, cfg);
        self.reset_hooks();
        self
    }

    /// Trusts these roots' servers to credit hearts (tests).
    pub fn with_hearts_trust(mut self, trust: TrustStore) -> Self {
        self.hearts_trust = trust;
        self
    }

    pub fn workshop_store(&self) -> &Arc<dyn WorkshopStore> {
        &self.workshop
    }

    pub fn hearts_trust(&self) -> &TrustStore {
        &self.hearts_trust
    }

    /// Another module's export and deletion hook (spec §12).
    pub fn add_hooks(&self, hooks: Arc<dyn AccountHooks>) {
        self.hooks
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(hooks);
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn issuer(&self) -> &str {
        &self.cfg.issuer
    }

    pub fn providers(&self) -> Vec<Provider> {
        self.upstreams.iter().map(|u| u.provider()).collect()
    }

    /// Configured providers that cannot be used yet (their app is not
    /// registered or its secret not set): the choice page names them as
    /// not available; discovery and the apps leave them out.
    pub fn unavailable_providers(&self) -> Vec<Provider> {
        self.unavailable.clone()
    }

    pub(crate) fn upstream(&self, p: Provider) -> Option<Arc<dyn Upstream>> {
        self.upstreams.iter().find(|u| u.provider() == p).cloned()
    }

    pub(crate) fn client(&self, id: &str) -> Option<&ClientConfig> {
        self.clients.iter().find(|c| c.id == id)
    }

    /// The origins allowed to call the token endpoint from a page.
    pub fn cors_origin_allowed(&self, origin: &str) -> bool {
        self.clients
            .iter()
            .any(|c| c.origins.iter().any(|o| o == origin))
    }

    pub(crate) fn eph(&self) -> std::sync::MutexGuard<'_, Ephemeral> {
        let mut e = self.eph.lock().unwrap_or_else(|e| e.into_inner());
        e.purge(self.now(), &self.cfg);
        e
    }

    pub fn discovery(&self) -> Discovery {
        let mut providers = self.providers();
        if self.email_accounts() {
            providers.push(Provider::Password);
        }
        Discovery::for_issuer(&self.cfg.issuer, providers)
    }

    /// E-mail accounts are offered (9.2 H5): the service can send mail.
    pub fn email_accounts(&self) -> bool {
        self.mailer.is_some()
    }

    pub fn jwks(&self) -> Jwks {
        self.keys.jwks()
    }

    /// Rotates the signing key when it is due (called periodically).
    pub fn maybe_rotate_keys(&self) -> Result<bool, String> {
        self.keys.maybe_rotate(self.now())
    }

    /// Rotates now (tests, an operator after a suspected leak).
    pub fn rotate_keys(&self) -> Result<(), String> {
        self.keys.rotate(self.now())
    }

    /// A verifier for our own access tokens with the current keys.
    pub fn verifier(&self) -> Verifier {
        Verifier::new(&self.cfg.issuer, &self.cfg.audience, self.jwks())
    }

    // ---- authorize -------------------------------------------------------

    fn redirect_allowed(client: &ClientConfig, uri: &str) -> bool {
        client.redirect_uris.iter().any(|u| u == uri)
            || client
                .loopback_path
                .as_deref()
                .is_some_and(|p| ocw_auth::client::is_loopback_redirect(uri, p))
    }

    pub(crate) fn back_to_app(&self, redirect_uri: &str, pairs: &[(&str, &str)]) -> String {
        let mut all: Vec<(&str, &str)> = pairs.to_vec();
        all.push(("iss", &self.cfg.issuer));
        let sep = if redirect_uri.contains('?') { '&' } else { '?' };
        format!("{redirect_uri}{sep}{}", ocw_auth::client::form(&all))
    }

    pub(crate) fn error_to_app(&self, req: &AppRequest, error: &str, description: &str) -> String {
        self.back_to_app(
            &req.redirect_uri,
            &[
                ("error", error),
                ("error_description", description),
                ("state", &req.state),
            ],
        )
    }

    /// Handles `/authorize` (blocking: the provider's discovery).
    pub fn authorize(&self, query: &[(String, String)]) -> Authorize {
        let get = |k: &str| query.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let Some(client) = get("client_id").and_then(|id| self.client(id)) else {
            return Authorize::Page("Unknown app (client_id).".into());
        };
        let Some(redirect_uri) = get("redirect_uri").filter(|u| Self::redirect_allowed(client, u))
        else {
            return Authorize::Page("This redirect URI is not registered for the app.".into());
        };
        let mut req = AppRequest {
            client_id: client.id.clone(),
            redirect_uri: redirect_uri.to_owned(),
            state: get("state").unwrap_or_default().to_owned(),
            nonce: get("nonce").map(str::to_owned),
            challenge: get("code_challenge").unwrap_or_default().to_owned(),
            scope: get("scope").unwrap_or("openid").to_owned(),
            link: None,
        };
        if get("response_type") != Some("code") {
            return Authorize::Redirect(self.error_to_app(
                &req,
                "unsupported_response_type",
                "only the authorization code flow",
            ));
        }
        if req.state.is_empty() || req.state.len() > 512 {
            return Authorize::Redirect(self.error_to_app(
                &req,
                "invalid_request",
                "state is required",
            ));
        }
        if get("code_challenge_method") != Some(pkce::METHOD)
            || !pkce::valid_challenge(&req.challenge)
        {
            return Authorize::Redirect(self.error_to_app(
                &req,
                "invalid_request",
                "PKCE with S256 is required",
            ));
        }
        let fresh = get("prompt").is_some_and(|p| p.split(' ').any(|p| p == "login"));
        let provider = match get("provider") {
            None => {
                // The choice page: the same request with each provider.
                let links = self
                    .providers()
                    .into_iter()
                    .map(|p| {
                        let mut q: Vec<(&str, &str)> = query
                            .iter()
                            .filter(|(k, _)| k != "provider")
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect();
                        q.push(("provider", p.id()));
                        (
                            p,
                            format!(
                                "{}/authorize?{}",
                                self.cfg.issuer,
                                ocw_auth::client::form(&q)
                            ),
                        )
                    })
                    .collect();
                let id = self.new_form(Target::App(req.clone()));
                return Authorize::Choose {
                    client: client.name.clone(),
                    links,
                    form: self.email_accounts().then(|| id.clone()),
                    req: id,
                    fresh,
                };
            }
            Some("password") if self.email_accounts() && get("link_ticket").is_none() => {
                // The e-mail sign-in alone (the apps' *Sign in with e-mail*).
                return Authorize::Password {
                    client: client.name.clone(),
                    form: self.new_form(Target::App(req)),
                    fresh,
                };
            }
            Some(p) => match Provider::parse(p).and_then(|p| self.upstream(p)) {
                Some(u) => u,
                None => {
                    return Authorize::Redirect(self.error_to_app(
                        &req,
                        "invalid_request",
                        "this sign-in provider is not available",
                    ));
                }
            },
        };
        let now = self.now();
        if let Some(ticket) = get("link_ticket") {
            let rec = self.eph().tickets.remove(&token_hash(ticket));
            match rec {
                Some(t)
                    if t.client_id == req.client_id
                        && t.challenge == req.challenge
                        && now < t.expires_at =>
                {
                    req.link = Some(t.account);
                }
                _ => {
                    return Authorize::Redirect(self.error_to_app(
                        &req,
                        "invalid_request",
                        "the link request expired; try again",
                    ));
                }
            }
        }
        let name = provider.provider();
        match self.start_provider(provider, Target::App(req.clone())) {
            Ok(url) => Authorize::Redirect(url),
            Err(e) => {
                tracing::warn!(provider = %name, error = %e, "provider sign-in failed to start");
                Authorize::Redirect(self.error_to_app(&req, "temporarily_unavailable", &e))
            }
        }
    }

    pub(crate) fn start_provider(
        &self,
        upstream: Arc<dyn Upstream>,
        target: Target,
    ) -> Result<String, String> {
        let (state, nonce, verifier) = (random_token(), random_token(), random_token());
        let now = self.now();
        let url = upstream.start(
            &StartRequest {
                state: &state,
                nonce: &nonce,
                verifier: &verifier,
            },
            now,
        )?;
        self.eph().logins.insert(
            state,
            PendingProvider {
                provider: upstream.provider(),
                target,
                nonce,
                verifier,
                created: now,
            },
        );
        Ok(url)
    }

    /// Handles `/callback/{provider}` (blocking: the code exchange).
    pub fn callback(&self, provider: Provider, query: &[(String, String)]) -> Callback {
        let get = |k: &str| query.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let page = |title: &str, text: &str| Callback::Page {
            title: title.into(),
            text: text.into(),
        };
        let Some(pending) = get("state").and_then(|s| self.eph().logins.remove(s)) else {
            return page(
                "Sign-in expired",
                "This sign-in has expired or was already used. Start it again from the app.",
            );
        };
        if pending.provider != provider {
            return page("Sign-in failed", "The answer came from another provider.");
        }
        let fail = |text: &str| match &pending.target {
            Target::App(req) => Callback::Redirect(self.error_to_app(req, "access_denied", text)),
            Target::Device(_) => page("Not signed in", text),
        };
        if get("error").is_some() {
            return fail(&format!("{provider} sign-in was cancelled."));
        }
        let Some(code) = get("code") else {
            return fail("No authorization code.");
        };
        let Some(upstream) = self.upstream(provider) else {
            return fail("This provider is not available.");
        };
        let start = StartRequest {
            state: "",
            nonce: &pending.nonce,
            verifier: &pending.verifier,
        };
        let identity = match upstream.finish(code, &start, get("scope"), self.now()) {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!(%provider, error = %e, "provider sign-in failed");
                return fail(&format!("{provider} sign-in failed: {e}"));
            }
        };
        let auth_time = self.now();
        match pending.target {
            Target::App(req) => {
                let (account, link) = match &req.link {
                    Some(acc) => match self.store.find_identity(provider, &identity.subject) {
                        Some(other) if &other != acc => {
                            return Callback::Redirect(self.error_to_app(
                                &req,
                                "access_denied",
                                &StoreError::LinkedElsewhere(provider).to_string(),
                            ));
                        }
                        _ => (acc.clone(), Some(identity)),
                    },
                    None => match self.sign_in(&identity) {
                        Ok(a) => (a, None),
                        Err(e @ StoreError::AddressInUse) => {
                            return Callback::Redirect(self.error_to_app(
                                &req,
                                "access_denied",
                                &e.to_string(),
                            ));
                        }
                        Err(e) => {
                            return Callback::Redirect(self.error_to_app(
                                &req,
                                "server_error",
                                &e.to_string(),
                            ));
                        }
                    },
                };
                self.finish(Target::App(req), account, auth_time, link)
            }
            Target::Device(hash) => {
                let account = match self.sign_in(&identity) {
                    Ok(a) => a,
                    Err(e) => return page("Not signed in", &e.to_string()),
                };
                self.finish(Target::Device(hash), account, auth_time, None)
            }
        }
    }

    /// The end of a sign-in (a provider's or the e-mail form's): a code
    /// back to the app, or the device approved.
    pub(crate) fn finish(
        &self,
        target: Target,
        account: String,
        auth_time: i64,
        link: Option<ProviderIdentity>,
    ) -> Callback {
        let page = |title: &str, text: &str| Callback::Page {
            title: title.into(),
            text: text.into(),
        };
        match target {
            Target::App(req) => {
                let code = random_token();
                let mut eph = self.eph();
                eph.codes.insert(
                    token_hash(&code),
                    AuthCode {
                        client_id: req.client_id.clone(),
                        redirect_uri: req.redirect_uri.clone(),
                        challenge: req.challenge.clone(),
                        nonce: req.nonce.clone(),
                        account,
                        scope: req.scope.clone(),
                        auth_time,
                        created: self.now(),
                        link,
                    },
                );
                drop(eph);
                Callback::Redirect(
                    self.back_to_app(&req.redirect_uri, &[("code", &code), ("state", &req.state)]),
                )
            }
            Target::Device(hash) => {
                let name = self
                    .store
                    .account(&account)
                    .map(|a| a.display_name)
                    .unwrap_or_default();
                let mut eph = self.eph();
                match eph.devices.get_mut(&hash) {
                    Some(d) if d.status == DeviceStatus::Pending && self.now() < d.expires_at => {
                        d.status = DeviceStatus::Approved { account, auth_time };
                        page(
                            "Device connected",
                            &format!("Signed in as {name}. You can go back to your device now."),
                        )
                    }
                    _ => page(
                        "Code expired",
                        "The code has expired. Ask the device for a new one.",
                    ),
                }
            }
        }
    }

    /// The account of a provider identity: found (its name refreshed) or
    /// created. Strava's tokens are kept encrypted.
    fn sign_in(&self, identity: &ProviderIdentity) -> Result<String, StoreError> {
        let now = self.now();
        let ident = Identity {
            provider: identity.provider,
            subject: identity.subject.clone(),
            name: identity.name.clone(),
            email: identity.email.clone(),
            linked_at: now,
            upload: identity.upload,
        };
        let account = match self
            .store
            .find_identity(identity.provider, &identity.subject)
        {
            Some(id) => {
                let linked_at = self
                    .store
                    .account(&id)
                    .and_then(|a| {
                        a.identities
                            .into_iter()
                            .find(|i| i.provider == identity.provider)
                    })
                    .map_or(now, |i| i.linked_at);
                self.store.link(&id, Identity { linked_at, ..ident })?;
                id
            }
            None => {
                // An e-mail account with this (verified) address exists:
                // never a second account, never a merge without proof
                // (9.2 H5) – the owner signs in with the password and adds
                // Google there.
                if let Some(email) = &identity.email
                    && self
                        .store
                        .find_identity(Provider::Password, &crate::email::email_key(email))
                        .is_some()
                {
                    return Err(StoreError::AddressInUse);
                }
                let id = format!("acc_{}", &token_hash(&random_token())[..24]);
                let name = if identity.name.trim().is_empty() {
                    "Rider".to_owned()
                } else {
                    identity.name.trim().chars().take(40).collect()
                };
                self.store.create_account(Account {
                    id: id.clone(),
                    display_name: name,
                    created_at: now,
                    identities: vec![ident],
                })?;
                tracing::info!(account = %id, provider = %identity.provider, "account created");
                id
            }
        };
        self.keep_tokens(&account, identity)?;
        Ok(account)
    }

    fn keep_tokens(&self, account: &str, identity: &ProviderIdentity) -> Result<(), StoreError> {
        if let Some(t) = &identity.tokens {
            self.store.put_secret(
                account,
                identity.provider,
                self.secrets.seal(account, identity.provider, t),
            )?;
        }
        Ok(())
    }

    /// The provider tokens kept for an account (the later Strava upload).
    pub fn provider_tokens(
        &self,
        account: &str,
        provider: Provider,
    ) -> Option<crate::secrets::ProviderTokens> {
        let s = self.store.secret(account, provider)?;
        self.secrets.open_sealed(account, provider, &s)
    }

    // ---- tokens ----------------------------------------------------------

    fn issue(
        &self,
        account: &Account,
        client_id: &str,
        scope: &str,
        auth_time: i64,
        nonce: Option<String>,
        family: Option<(String, i64)>,
    ) -> Result<TokenResponse, OAuthError> {
        let now = self.now();
        let t = &self.cfg.tokens;
        let providers: Vec<String> = account
            .identities
            .iter()
            .map(|i| i.provider.id().to_owned())
            .collect();
        let (kid, key) = self.keys.active();
        let access = AccessClaims {
            iss: self.cfg.issuer.clone(),
            sub: account.id.clone(),
            aud: self.cfg.audience.clone(),
            exp: now + t.access_s,
            iat: now,
            jti: random_token(),
            client_id: client_id.to_owned(),
            scope: scope.to_owned(),
            name: account.display_name.clone(),
            auth_time,
            providers: providers.clone(),
        };
        let id_token = scope.split(' ').any(|s| s == "openid").then(|| {
            sign(
                &IdClaims {
                    iss: self.cfg.issuer.clone(),
                    sub: account.id.clone(),
                    aud: client_id.to_owned(),
                    exp: now + t.id_s,
                    iat: now,
                    auth_time,
                    nonce,
                    name: account.display_name.clone(),
                    providers,
                },
                &key,
                &kid,
                TYP_ID,
            )
        });
        let refresh = random_token();
        let (family, family_created) = family.unwrap_or_else(|| (random_token(), now));
        let store = |e: StoreError| err(500, "server_error", e.to_string());
        self.store
            .put_refresh(RefreshRecord {
                hash: token_hash(&refresh),
                family,
                account: account.id.clone(),
                client_id: client_id.to_owned(),
                scope: scope.to_owned(),
                auth_time,
                family_created,
                created_at: now,
                used: false,
                revoked: false,
            })
            .map_err(store)?;
        self.store
            .purge_refresh(now - t.refresh_idle_s)
            .map_err(store)?;
        Ok(TokenResponse {
            access_token: sign(&access, &key, &kid, TYP_ACCESS),
            token_type: "Bearer".into(),
            expires_in: t.access_s,
            refresh_token: Some(refresh),
            id_token,
            scope: Some(scope.to_owned()),
        })
    }

    /// Handles `/token`.
    pub fn token(&self, form: &[(String, String)]) -> Result<TokenResponse, OAuthError> {
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let client_id = get("client_id").unwrap_or_default();
        if self.client(client_id).is_none() {
            return Err(err(401, "invalid_client", "unknown client"));
        }
        match get("grant_type") {
            Some("authorization_code") => self.redeem_code(
                client_id,
                get("code").unwrap_or_default(),
                get("redirect_uri").unwrap_or_default(),
                get("code_verifier").unwrap_or_default(),
            ),
            Some("refresh_token") => {
                self.refresh(client_id, get("refresh_token").unwrap_or_default())
            }
            Some(ocw_auth::oidc::GRANT_SIGNIN_CODE) => {
                self.redeem_signin_code(client_id, get("code").unwrap_or_default())
            }
            Some(GRANT_DEVICE_CODE) => {
                self.poll_device(client_id, get("device_code").unwrap_or_default())
            }
            _ => Err(err(400, "unsupported_grant_type", "unsupported grant_type")),
        }
    }

    fn redeem_code(
        &self,
        client_id: &str,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<TokenResponse, OAuthError> {
        let (hash, rec) = self.take_code(client_id, code, redirect_uri, verifier)?;
        let account = self
            .store
            .account(&rec.account)
            .ok_or_else(|| invalid_grant("no account"))?;
        let family = random_token();
        let resp = self.issue(
            &account,
            client_id,
            &rec.scope,
            rec.auth_time,
            rec.nonce,
            Some((family.clone(), self.now())),
        )?;
        self.eph().redeemed.insert(hash, (family, self.now()));
        Ok(resp)
    }

    /// A one-time sign-in code for `account` and the `kind` of app (the
    /// signed-in account page, spec 9.2 *Sign-in from the account page*):
    /// its text (12 characters, see [`crate::signin_code`]); only its hash
    /// is kept, for [`crate::signin_code::CODE_S`] seconds.
    pub fn new_signin_code(
        &self,
        account: &str,
        kind: crate::signin_code::AppKind,
        auth_time: i64,
    ) -> String {
        let now = self.now();
        let mut eph = self.eph();
        let code = loop {
            let c = crate::signin_code::from_random(&crate::random_bytes::<12>());
            if !eph.signin_codes.contains_key(&token_hash(&c)) {
                break c;
            }
        };
        eph.signin_codes.insert(
            token_hash(&code),
            crate::signin_code::SigninCode {
                account: account.to_owned(),
                kind,
                created: now,
                auth_time,
            },
        );
        tracing::info!(%account, kind = kind.id(), "one-time sign-in code made");
        code
    }

    /// `/token` with a sign-in code: single use (a refused attempt uses it
    /// up too), valid [`crate::signin_code::CODE_S`] seconds, only for the
    /// app kind it was made for; the app gets a sign-in of its own (a new
    /// refresh family, listed under the account's sessions).
    fn redeem_signin_code(&self, client_id: &str, code: &str) -> Result<TokenResponse, OAuthError> {
        use crate::signin_code::{CODE_S, REFUSED, normalize};
        let Some(code) = normalize(code) else {
            return Err(invalid_grant(REFUSED));
        };
        let rec = self.eph().signin_codes.remove(&token_hash(&code));
        let Some(rec) = rec else {
            return Err(invalid_grant(REFUSED));
        };
        if self.now() - rec.created >= CODE_S {
            return Err(invalid_grant(REFUSED));
        }
        if !rec.kind.accepts(client_id) {
            return Err(invalid_grant(
                "This sign-in code was made for another app. Make a new one on your account page.",
            ));
        }
        let account = self
            .store
            .account(&rec.account)
            .ok_or_else(|| invalid_grant("no account"))?;
        tracing::info!(account = %rec.account, client = client_id, "signed in with a one-time sign-in code");
        self.issue(
            &account,
            client_id,
            ocw_auth::oidc::APP_SCOPE,
            rec.auth_time,
            None,
            Some((random_token(), self.now())),
        )
    }

    /// The account page's code (9.2 H6): checked like an app's – single
    /// use, its client, redirect URI and PKCE verifier – and a link it
    /// carries committed, but no tokens: the sign-in becomes a web
    /// session. `(account, auth_time)`.
    pub(crate) fn redeem_web_code(
        &self,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<(String, i64), OAuthError> {
        let (_, rec) =
            self.take_code(ocw_auth::CLIENT_ACCOUNT_WEB, code, redirect_uri, verifier)?;
        Ok((rec.account, rec.auth_time))
    }

    /// Uses a code (its hash and record): single use, bound to the client,
    /// the redirect URI and the PKCE challenge; a link it carries is
    /// committed now.
    fn take_code(
        &self,
        client_id: &str,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<(String, AuthCode), OAuthError> {
        let hash = token_hash(code);
        let removed = self.eph().codes.remove(&hash);
        let Some(rec) = removed else {
            // A code used twice: revoke what the first use gave (RFC 6749
            // §4.1.2, RFC 9700 §4.5).
            let first = self.eph().redeemed.remove(&hash);
            if let Some((family, _)) = first {
                tracing::warn!("authorization code reused: tokens revoked");
                let _ = self.store.revoke_family(&family);
            }
            return Err(invalid_grant("unknown or used code"));
        };
        if rec.client_id != client_id || rec.redirect_uri != redirect_uri {
            return Err(invalid_grant(
                "the code belongs to another client or redirect URI",
            ));
        }
        if self.now() - rec.created >= self.cfg.tokens.code_s {
            return Err(invalid_grant("code expired"));
        }
        if !pkce::matches(verifier, &rec.challenge) {
            return Err(invalid_grant("PKCE verification failed"));
        }
        if let Some(identity) = &rec.link {
            let now = self.now();
            self.store
                .link(
                    &rec.account,
                    Identity {
                        provider: identity.provider,
                        subject: identity.subject.clone(),
                        name: identity.name.clone(),
                        email: identity.email.clone(),
                        linked_at: now,
                        upload: identity.upload,
                    },
                )
                .map_err(|e| invalid_grant(&e.to_string()))?;
            self.keep_tokens(&rec.account, identity)
                .map_err(|e| err(500, "server_error", e.to_string()))?;
            tracing::info!(account = %rec.account, provider = %identity.provider, "provider linked");
            self.notify_change(
                &rec.account,
                crate::templates::Change::Linked(identity.provider),
            );
        }
        Ok((hash, rec))
    }

    fn refresh(&self, client_id: &str, token: &str) -> Result<TokenResponse, OAuthError> {
        let store = |e: StoreError| err(500, "server_error", e.to_string());
        let Some(rec) = self.store.use_refresh(&token_hash(token)).map_err(store)? else {
            return Err(invalid_grant("unknown refresh token"));
        };
        if rec.client_id != client_id {
            return Err(invalid_grant("the refresh token belongs to another client"));
        }
        if rec.revoked {
            return Err(invalid_grant("refresh token revoked"));
        }
        if rec.used {
            // Reuse of a rotated token: someone has a copy. End the sign-in.
            tracing::warn!(account = %rec.account, "refresh token reuse detected: sign-in revoked");
            self.store.revoke_family(&rec.family).map_err(store)?;
            return Err(invalid_grant("refresh token reused; sign in again"));
        }
        let now = self.now();
        let t = &self.cfg.tokens;
        if now - rec.created_at > t.refresh_idle_s || now - rec.family_created > t.refresh_max_s {
            return Err(invalid_grant("refresh token expired"));
        }
        let account = self
            .store
            .account(&rec.account)
            .ok_or_else(|| invalid_grant("no account"))?;
        self.issue(
            &account,
            client_id,
            &rec.scope,
            rec.auth_time,
            None,
            Some((rec.family, rec.family_created)),
        )
    }

    /// Handles `/revoke` (RFC 7009): a refresh token ends its sign-in.
    /// Always succeeds (no oracle).
    pub fn revoke(&self, form: &[(String, String)]) {
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let token = get("token").unwrap_or_default();
        if let Some(rec) = self.store.refresh(&token_hash(token))
            && get("client_id") == Some(rec.client_id.as_str())
        {
            let _ = self.store.revoke_family(&rec.family);
        }
    }

    // ---- device flow -----------------------------------------------------

    /// Handles `/device_authorization`.
    pub fn device_authorization(
        &self,
        form: &[(String, String)],
    ) -> Result<DeviceAuthorization, OAuthError> {
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let client = get("client_id")
            .and_then(|id| self.client(id))
            .ok_or_else(|| err(401, "invalid_client", "unknown client"))?;
        if !client.device {
            return Err(err(
                400,
                "unauthorized_client",
                "this app does not use the device flow",
            ));
        }
        let device_code = random_token();
        let now = self.now();
        let t = &self.cfg.tokens;
        let mut eph = self.eph();
        let user_code = loop {
            let r = crate::random_bytes::<8>();
            let c: String = r
                .iter()
                .map(|b| USER_CODE_CHARS[*b as usize % USER_CODE_CHARS.len()] as char)
                .collect();
            let c = format!("{}-{}", &c[..4], &c[4..]);
            if !eph.user_codes.contains_key(&c) {
                break c;
            }
        };
        let hash = token_hash(&device_code);
        eph.user_codes.insert(user_code.clone(), hash.clone());
        eph.devices.insert(
            hash,
            DeviceGrant {
                client_id: client.id.clone(),
                scope: get("scope").unwrap_or("openid").to_owned(),
                user_code: user_code.clone(),
                expires_at: now + t.device_s,
                interval: t.device_interval_s,
                last_poll: None,
                status: DeviceStatus::Pending,
            },
        );
        let uri = format!("{}/device", self.cfg.issuer);
        Ok(DeviceAuthorization {
            device_code,
            verification_uri_complete: Some(format!("{uri}?user_code={user_code}")),
            user_code,
            verification_uri: uri,
            expires_in: t.device_s,
            interval: t.device_interval_s,
        })
    }

    fn poll_device(&self, client_id: &str, device_code: &str) -> Result<TokenResponse, OAuthError> {
        let now = self.now();
        let hash = token_hash(device_code);
        let mut eph = self.eph();
        let Some(d) = eph.devices.get_mut(&hash) else {
            return Err(err(400, "expired_token", "unknown or expired device code"));
        };
        if d.client_id != client_id {
            return Err(invalid_grant("the device code belongs to another client"));
        }
        if now >= d.expires_at {
            let user_code = d.user_code.clone();
            eph.devices.remove(&hash);
            eph.user_codes.remove(&user_code);
            return Err(err(400, "expired_token", "the code expired"));
        }
        if let Some(last) = d.last_poll
            && now - last < d.interval
        {
            d.interval += 5;
            d.last_poll = Some(now);
            return Err(err(
                400,
                "slow_down",
                format!("poll every {} s", d.interval),
            ));
        }
        d.last_poll = Some(now);
        match d.status.clone() {
            DeviceStatus::Pending => Err(err(
                400,
                "authorization_pending",
                "waiting for the confirmation",
            )),
            DeviceStatus::Denied => {
                let user_code = d.user_code.clone();
                eph.devices.remove(&hash);
                eph.user_codes.remove(&user_code);
                Err(err(400, "access_denied", "the sign-in was cancelled"))
            }
            DeviceStatus::Approved { account, auth_time } => {
                let (user_code, scope) = (d.user_code.clone(), d.scope.clone());
                eph.devices.remove(&hash);
                eph.user_codes.remove(&user_code);
                drop(eph);
                let account = self
                    .store
                    .account(&account)
                    .ok_or_else(|| invalid_grant("no account"))?;
                self.issue(&account, client_id, &scope, auth_time, None, None)
            }
        }
    }

    /// `XXXX-XXXX` from what the user typed (case, spaces and dashes
    /// ignored), if it can be a code.
    pub fn normalize_user_code(input: &str) -> Option<String> {
        let c: String = input
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        (c.len() == 8 && c.bytes().all(|b| USER_CODE_CHARS.contains(&b)))
            .then(|| format!("{}-{}", &c[..4], &c[4..]))
    }

    /// The app waiting for this code (its name), if the code is pending.
    pub fn device_lookup(&self, user_code: &str) -> Option<String> {
        let code = Self::normalize_user_code(user_code)?;
        let now = self.now();
        let eph = self.eph();
        let d = eph.devices.get(eph.user_codes.get(&code)?)?;
        (d.status == DeviceStatus::Pending && now < d.expires_at).then(|| {
            self.client(&d.client_id)
                .map_or_else(|| d.client_id.clone(), |c| c.name.clone())
        })
    }

    /// The user confirmed the code with a provider: its sign-in URL.
    pub fn device_start(&self, user_code: &str, provider: Provider) -> Result<String, String> {
        let code = Self::normalize_user_code(user_code).ok_or("not a code")?;
        let hash = self
            .eph()
            .user_codes
            .get(&code)
            .cloned()
            .ok_or("unknown or expired code")?;
        let upstream = self
            .upstream(provider)
            .ok_or("this provider is not available")?;
        self.start_provider(upstream, Target::Device(hash))
    }

    /// The device code's grant (its hash), if pending (the e-mail form of
    /// the device page, 9.2 H5).
    pub(crate) fn device_target(&self, user_code: &str) -> Option<String> {
        let code = Self::normalize_user_code(user_code)?;
        let now = self.now();
        let eph = self.eph();
        let hash = eph.user_codes.get(&code)?;
        let d = eph.devices.get(hash)?;
        (d.status == DeviceStatus::Pending && now < d.expires_at).then(|| hash.clone())
    }

    /// The user cancelled on the device page.
    pub fn device_deny(&self, user_code: &str) {
        let Some(code) = Self::normalize_user_code(user_code) else {
            return;
        };
        let mut eph = self.eph();
        if let Some(hash) = eph.user_codes.get(&code).cloned()
            && let Some(d) = eph.devices.get_mut(&hash)
            && d.status == DeviceStatus::Pending
        {
            d.status = DeviceStatus::Denied;
        }
    }

    // ---- account API -----------------------------------------------------

    /// The claims of a bearer access token for our own API.
    pub fn bearer(&self, authorization: Option<&str>) -> Result<AccessClaims, OAuthError> {
        let token = authorization
            .and_then(|h| {
                h.strip_prefix("Bearer ")
                    .or_else(|| h.strip_prefix("bearer "))
            })
            .ok_or_else(|| err(401, "invalid_token", "a bearer token is required"))?;
        let claims = self
            .verifier()
            .verify(token.trim(), self.now())
            .map_err(|e| err(401, "invalid_token", e.to_string()))?;
        if self.store.account(&claims.sub).is_none() {
            return Err(err(401, "invalid_token", "the account no longer exists"));
        }
        Ok(claims)
    }

    fn user_info(&self, account: &Account) -> UserInfo {
        UserInfo {
            sub: account.id.clone(),
            name: account.display_name.clone(),
            providers: account
                .identities
                .iter()
                .map(|i| LinkedProvider {
                    provider: i.provider,
                    name: i.name.clone(),
                    linked_at: i.linked_at,
                    upload: i.upload,
                })
                .collect(),
            // The e-mail account's address first (9.2 H5), else Google's.
            email: [Provider::Password, Provider::Google]
                .into_iter()
                .find_map(|p| {
                    account
                        .identities
                        .iter()
                        .find(|i| i.provider == p)
                        .and_then(|i| i.email.clone())
                }),
        }
    }

    pub fn userinfo(&self, authorization: Option<&str>) -> Result<UserInfo, OAuthError> {
        let c = self.bearer(authorization)?;
        let a = self
            .store
            .account(&c.sub)
            .ok_or_else(|| err(401, "invalid_token", "no account"))?;
        Ok(self.user_info(&a))
    }

    /// `POST /account/link`: a ticket for linking another provider, bound
    /// to the app's PKCE challenge of the sign-in that follows.
    pub fn link_ticket(
        &self,
        authorization: Option<&str>,
        form: &[(String, String)],
    ) -> Result<LinkTicket, OAuthError> {
        let c = self.bearer(authorization)?;
        let challenge = form
            .iter()
            .find(|(k, _)| k == "code_challenge")
            .map(|(_, v)| v.as_str())
            .filter(|ch| pkce::valid_challenge(ch))
            .ok_or_else(|| err(400, "invalid_request", "code_challenge (S256) is required"))?;
        let ticket = random_token();
        let ttl = self.cfg.tokens.link_ticket_s;
        self.eph().tickets.insert(
            token_hash(&ticket),
            TicketRec {
                account: c.sub,
                client_id: c.client_id,
                challenge: challenge.to_owned(),
                expires_at: self.now() + ttl,
            },
        );
        Ok(LinkTicket {
            link_ticket: ticket,
            expires_in: ttl,
        })
    }

    /// A link ticket of the account page (9.2 H6): its signed-in account,
    /// its own client and the challenge of the sign-in that follows.
    pub(crate) fn web_link_ticket(&self, account: &str, challenge: &str) -> String {
        let ticket = random_token();
        let expires_at = self.now() + self.cfg.tokens.link_ticket_s;
        self.eph().tickets.insert(
            token_hash(&ticket),
            TicketRec {
                account: account.to_owned(),
                client_id: ocw_auth::CLIENT_ACCOUNT_WEB.to_owned(),
                challenge: challenge.to_owned(),
                expires_at,
            },
        );
        ticket
    }

    /// `DELETE /account/providers/{provider}`.
    pub fn unlink(
        &self,
        authorization: Option<&str>,
        provider: Provider,
    ) -> Result<UserInfo, OAuthError> {
        let c = self.bearer(authorization)?;
        self.unlink_account(&c.sub, provider)?;
        let a = self
            .store
            .account(&c.sub)
            .ok_or_else(|| err(401, "invalid_token", "no account"))?;
        Ok(self.user_info(&a))
    }

    /// Unlinks a sign-in of the account – never the last one – with the
    /// notice mail (the API's `DELETE /account/providers/{p}` and the
    /// account page, 9.2 H6).
    pub fn unlink_account(&self, account: &str, provider: Provider) -> Result<(), OAuthError> {
        // The address the notice goes to, before it may be gone.
        let contact = self.contact(account);
        self.store.unlink(account, provider).map_err(|e| match e {
            StoreError::LastIdentity(_) | StoreError::NotLinked(_) => {
                err(409, "conflict", e.to_string())
            }
            e => err(500, "server_error", e.to_string()),
        })?;
        tracing::info!(%account, %provider, "provider unlinked");
        if provider == Provider::Password
            && let Err(e) = self.email.delete_password(account)
        {
            tracing::warn!(error = %e, "deleting the password");
        }
        if let Some((to, lang)) = contact {
            self.queue_mail(crate::templates::changed(
                lang,
                &to,
                crate::templates::Change::Unlinked(provider),
            ));
        }
        Ok(())
    }

    /// `GET /account/export` (spec §12): the account and every module's
    /// data. Never tokens.
    pub fn export(&self, authorization: Option<&str>) -> Result<serde_json::Value, OAuthError> {
        let c = self.bearer(authorization)?;
        self.export_account(&c.sub)
    }

    /// The account's export (the API's and the account page's): the
    /// account, its sign-ins, the signed-in apps (no token, no id of one)
    /// and every module's data – never a hash, token or secret.
    pub fn export_account(&self, account: &str) -> Result<serde_json::Value, OAuthError> {
        let a = self
            .store
            .account(account)
            .ok_or_else(|| err(401, "invalid_token", "no account"))?;
        let mut modules = serde_json::Map::new();
        for h in self.hooks.read().unwrap_or_else(|e| e.into_inner()).iter() {
            modules.insert(h.name().to_owned(), h.export(&a.id));
        }
        Ok(serde_json::json!({
            "format": "ocw-account-export/1",
            "exported_at": self.now(),
            "account": {
                "id": a.id,
                "display_name": a.display_name,
                "created_at": a.created_at,
                "identities": a.identities.iter().map(|i| serde_json::json!({
                    "provider": i.provider,
                    "subject": i.subject,
                    "name": i.name,
                    "email": i.email,
                    "linked_at": i.linked_at,
                    "upload": i.upload,
                })).collect::<Vec<_>>(),
            },
            "app_sign_ins": self.app_sessions(&a.id).iter().map(|f| serde_json::json!({
                "app": f.client_id,
                "signed_in_at": f.signed_in,
                "last_used_at": f.last_used,
            })).collect::<Vec<_>>(),
            "modules": modules,
        }))
    }

    /// `DELETE /account` (spec §12): wants a recent sign-in; deletes the
    /// account, its identities, tokens and secrets, and tells every module.
    pub fn delete_account(&self, authorization: Option<&str>) -> Result<(), OAuthError> {
        let c = self.bearer(authorization)?;
        if self.now() - c.auth_time > self.cfg.tokens.recent_auth_s {
            return Err(err(
                403,
                "login_required",
                "sign in again to delete the account",
            ));
        }
        self.delete_account_now(&c.sub)
    }

    /// Deletes the account at once – the caller checked the recent
    /// sign-in – with every module's data, and mails the goodbye.
    pub(crate) fn delete_account_now(&self, account: &str) -> Result<(), OAuthError> {
        let contact = self.contact(account);
        for h in self.hooks.read().unwrap_or_else(|e| e.into_inner()).iter() {
            h.delete(account);
        }
        self.portraits.forget(account);
        self.store
            .delete_account(account)
            .map_err(|e| err(500, "server_error", e.to_string()))?;
        tracing::info!(%account, "account deleted");
        if let Some((to, lang)) = contact {
            self.queue_mail(crate::templates::deleted(lang, &to));
        }
        Ok(())
    }
}
