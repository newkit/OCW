//! The backend's configuration (`config/accounts.toml`, git-ignored; the
//! template is `services/accounts/accounts.example.toml`). Client secrets live only
//! here, never in the repository or the apps (spec §9.1).

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Strava's endpoints (https://developers.strava.com/docs/authentication/).
pub const STRAVA_AUTHORIZE_URL: &str = "https://www.strava.com/oauth/authorize";
pub const STRAVA_TOKEN_URL: &str = "https://www.strava.com/oauth/token";
/// Google's issuer (discovery at `/.well-known/openid-configuration`).
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The public base URL of the backend, without a trailing slash: the
    /// `iss` of our tokens and the base of every endpoint (a public HTTPS
    /// domain for real sign-ins; `http://127.0.0.1:PORT` in development).
    pub issuer: String,
    /// Where the HTTP server listens (behind a TLS reverse proxy in
    /// production).
    #[serde(default = "default_listen")]
    pub listen: String,
    /// The `aud` of access tokens: what the game servers check.
    #[serde(default = "default_audience")]
    pub audience: String,
    #[serde(default)]
    pub tokens: Lifetimes,
    #[serde(default)]
    pub keys: KeyConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    /// The apps (public clients with PKCE). Empty: the built-in three
    /// ([`Config::default_clients`]).
    #[serde(default)]
    pub clients: Vec<ClientConfig>,
    #[serde(default)]
    pub google: Option<GoogleConfig>,
    #[serde(default)]
    pub strava: Option<StravaConfig>,
    #[serde(default)]
    pub rate_limit: RateLimit,
    /// Who may credit hearts (spec 14 Phase 4, 4O Q19).
    #[serde(default)]
    pub hearts: HeartsConfig,
    /// The outgoing mail (spec 9.2 H4). With it, e-mail accounts (H5) are
    /// offered; without it (`None`), only Google and Strava.
    #[serde(default)]
    pub mail: Option<MailConfig>,
    /// The passwords of the e-mail accounts (H5).
    #[serde(default)]
    pub password: PasswordConfig,
    /// The browser app's page (spec 9.2.1 P5): the account page's
    /// *Workshop* and *Dressing room* buttons open it with `open=workshop`
    /// / `open=mirror` and `return=` this service's account page. It may
    /// carry options of its own (`?auth=…` in development). `None`: no
    /// buttons (the page says the workshop is in the apps).
    #[serde(default)]
    pub ride_app: Option<String>,
    /// *Download OCW* on the account page (spec 9.2 H6): where the newest
    /// release is read.
    #[serde(default)]
    pub downloads: DownloadsConfig,
    /// The rider's portrait (spec 9.2.1 P4): the worker's token and the
    /// queue's rules.
    #[serde(default)]
    pub portraits: PortraitsConfig,
}

/// The rider's portrait (spec 9.2.1 P4): the worker (`ocw-portrait serve`
/// on the same machine) fetches jobs and hands the PNGs back on the
/// loopback interface with this token; the queue waits for a look to
/// settle and renders an account at most once a minute.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PortraitsConfig {
    /// The environment variable that holds the worker's token (the deploy
    /// server: `OCW_PORTRAIT_TOKEN` from `/etc/ocw/portrait-token.env`).
    /// `None`, unset or shorter than 32 characters: no worker – the pages
    /// show the flat drawing (P2).
    pub worker_token_env: Option<String>,
    /// Seconds a change waits before it is rendered (later changes within
    /// it are coalesced).
    pub debounce_s: i64,
    /// Seconds between two renders of one account.
    pub per_account_s: i64,
    /// Seconds a job handed to the worker may take before it is handed
    /// out again.
    pub job_timeout_s: i64,
}

impl Default for PortraitsConfig {
    fn default() -> Self {
        Self {
            worker_token_env: None,
            debounce_s: 10,
            per_account_s: 60,
            job_timeout_s: 120,
        }
    }
}

impl PortraitsConfig {
    /// The worker's token, when one is set (≥ 32 characters).
    pub fn worker_token(&self) -> Option<String> {
        let v = std::env::var(self.worker_token_env.as_deref()?).ok()?;
        let v = v.trim().to_owned();
        (v.len() >= 32).then_some(v)
    }
}

/// The account page's *Download OCW* (spec 9.2 H6): the files site's
/// `releases/latest.json` (`deploy-server.sh publish-release`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DownloadsConfig {
    /// `releases/latest.json`: a local path (the deploy server's files
    /// site) or an `https://` URL. `None`: the page links `releases`'
    /// latest release only.
    pub latest: Option<String>,
    /// Seconds a reading is kept before the file is read again.
    pub refresh_s: u64,
    /// The release pages (GitHub): `…/tag/vX.Y.Z` for the version read,
    /// `…/latest` without one.
    pub releases: String,
    /// *Play in the browser*: the live page (`None`: `ride_app`).
    pub play: Option<String>,
}

impl Default for DownloadsConfig {
    fn default() -> Self {
        Self {
            latest: None,
            refresh_s: 300,
            releases: "https://github.com/newkit/OCW/releases".into(),
            play: None,
        }
    }
}

/// How the service sends its mails (spec 9.2 H4): to the machine's own
/// Postfix on the loopback interface (no login, no TLS: nothing but the
/// machine reaches it), which signs or relays them.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MailConfig {
    /// `smtp` (the server) or `dir` (development: each mail as a file in
    /// `dir`, nothing sent).
    pub transport: MailTransport,
    /// The SMTP server, `host:port` (plain SMTP; loopback only).
    pub smtp: String,
    /// `transport = "dir"`: where the mails are written.
    pub dir: Option<PathBuf>,
    /// The sender (header From; the deploy kit renders the machine's
    /// `mail_from`): `Open Cycling World <noreply@example.org>`.
    pub from: String,
    /// Mails to one address at most per hour and per day (more are
    /// dropped silently: no answer reveals it).
    pub per_address_hour: u32,
    pub per_address_day: u32,
    /// A mail not delivered within this many hours is given up.
    pub retry_hours: i64,
    /// Seconds between the mailer's looks at the outbox (it also wakes
    /// at once when a mail is written); 0: no mailer task (tests).
    pub poll_s: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailTransport {
    #[default]
    Smtp,
    Dir,
}

impl Default for MailConfig {
    fn default() -> Self {
        Self {
            transport: MailTransport::Smtp,
            smtp: "127.0.0.1:25".into(),
            dir: None,
            from: "Open Cycling World <noreply@example.org>".into(),
            per_address_hour: 3,
            per_address_day: 10,
            retry_hours: 24,
            poll_s: 5,
        }
    }
}

/// Argon2id's parameters for the e-mail accounts' passwords (spec 9.2
/// H5; RFC 9106's second recommendation is m = 64 MiB, t = 3, p = 4 –
/// one lane here: the server's cores serve the requests).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PasswordConfig {
    /// Memory per hashing, KiB.
    pub memory_kib: u32,
    /// Passes.
    pub iterations: u32,
    /// Lanes.
    pub parallelism: u32,
    /// Hashings at once (the others wait): memory_kib × this is the most
    /// memory passwords take.
    pub max_parallel: usize,
}

impl Default for PasswordConfig {
    fn default() -> Self {
        Self {
            memory_kib: 65_536,
            iterations: 3,
            parallelism: 1,
            max_parallel: 4,
        }
    }
}

/// The trust of ride credits (Q19 (a)): game servers whose signing key
/// one of these roots certified (the key hierarchy of spec 4.7) credit
/// hearts directly; every other ride counts through the uploaded summary.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeartsConfig {
    /// Root public key files (`*.pub.json` of `world-builder keys
    /// init-root`): the project's root key. Empty: no server credits
    /// directly.
    pub roots: Vec<PathBuf>,
    /// Revoked key ids (16 hex digits): roots or servers' signing keys.
    pub revoked: Vec<String>,
}

fn default_listen() -> String {
    "127.0.0.1:8480".into()
}

fn default_audience() -> String {
    ocw_auth::DEFAULT_AUDIENCE.into()
}

/// Token lifetimes in seconds (short access tokens, RFC 9700 §2.2).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Lifetimes {
    pub access_s: i64,
    pub id_s: i64,
    /// A refresh token unused this long expires (idle timeout).
    pub refresh_idle_s: i64,
    /// A refresh token family ends this long after the sign-in.
    pub refresh_max_s: i64,
    pub code_s: i64,
    /// A sign-in at a provider must come back within this time.
    pub login_s: i64,
    pub device_s: i64,
    pub device_interval_s: i64,
    pub link_ticket_s: i64,
    /// Account deletion wants a sign-in at most this old.
    pub recent_auth_s: i64,
    /// A web session of the account page (spec 9.2 H6) unused this long
    /// ends (idle timeout).
    pub web_idle_s: i64,
    /// A web session ends this long after its sign-in at the latest.
    pub web_max_s: i64,
}

impl Default for Lifetimes {
    fn default() -> Self {
        Self {
            access_s: 600,
            id_s: 600,
            refresh_idle_s: 30 * 86_400,
            refresh_max_s: 180 * 86_400,
            code_s: 60,
            login_s: 600,
            device_s: 600,
            device_interval_s: 5,
            link_ticket_s: 300,
            recent_auth_s: 900,
            web_idle_s: 86_400,
            web_max_s: 14 * 86_400,
        }
    }
}

/// The signing keys: kept in `dir` (mode 0600), rotated every
/// `rotate_days`; the previous key stays in the JWKS until no token it
/// signed can be valid any more.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeyConfig {
    /// `None`: keys in memory only (tests, `--auth-dev`).
    pub dir: Option<PathBuf>,
    pub rotate_days: i64,
}

impl Default for KeyConfig {
    fn default() -> Self {
        Self {
            dir: None,
            rotate_days: 30,
        }
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    /// `memory` (tests, development), `file` (one JSON file, 0600) or
    /// `postgres` (the hosted backend, 4O; also the workshop and hearts).
    pub kind: StorageKind,
    pub path: Option<PathBuf>,
    /// `postgres`: the connection URL (`postgres://user:password@host/db`).
    /// It holds the password, so it is better left out here and given by
    /// the environment variable `url_env` names (hostings often set
    /// `DATABASE_URL`).
    pub url: Option<String>,
    /// `postgres`: the environment variable with the URL (default
    /// `DATABASE_URL`) when `url` is not set.
    pub url_env: Option<String>,
    /// `postgres`: the most connections the backend opens (default 8).
    pub max_connections: Option<u32>,
    /// The 32-byte key that encrypts the stored provider tokens (Strava),
    /// created on first start (0600). `None`: a key in memory (tokens die
    /// with the process).
    pub secrets_key: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    #[default]
    Memory,
    File,
    Postgres,
}

/// Never prints the database URL (it holds the password).
impl fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageConfig")
            .field("kind", &self.kind)
            .field("path", &self.path)
            .field("url", &self.url.as_ref().map(|_| "***"))
            .field("url_env", &self.url_env)
            .field("max_connections", &self.max_connections)
            .field("secrets_key", &self.secrets_key)
            .finish()
    }
}

impl StorageConfig {
    /// The PostgreSQL URL: `url`, else the environment variable `url_env`
    /// (default `DATABASE_URL`).
    pub fn database_url(&self) -> Result<String, String> {
        if let Some(u) = &self.url {
            return Ok(u.clone());
        }
        let var = self.url_env.as_deref().unwrap_or("DATABASE_URL");
        std::env::var(var).map_err(|_| {
            format!(
                "storage.kind = \"postgres\" needs storage.url or the environment variable {var}"
            )
        })
    }
}

/// One app.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    pub id: String,
    /// Shown on the device page ("Open Cycling World kiosk").
    pub name: String,
    /// Exact redirect URIs (the browser app's page).
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    /// Loopback redirects on any port (RFC 8252 §7.3) with this path.
    #[serde(default)]
    pub loopback_path: Option<String>,
    /// The device flow (kiosk, VR headset).
    #[serde(default)]
    pub device: bool,
    /// Origins allowed to call the token endpoint from a page (CORS).
    #[serde(default)]
    pub origins: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoogleConfig {
    pub client_id: String,
    /// The client secret itself (development); on a server better
    /// `client_secret_env`. Empty or a placeholder (`CHANGE-ME`): Google
    /// is shown as not available.
    #[serde(default)]
    pub client_secret: String,
    /// The environment variable holding the client secret (the deploy
    /// server: `OCW_GOOGLE_CLIENT_SECRET` from its secrets file); it wins
    /// over `client_secret` when set and not empty.
    #[serde(default)]
    pub client_secret_env: Option<String>,
    /// The OpenID provider (tests: the fake's URL).
    #[serde(default = "google_issuer")]
    pub issuer: String,
}

fn google_issuer() -> String {
    GOOGLE_ISSUER.into()
}

impl fmt::Debug for GoogleConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "GoogleConfig {{ client_id: {}, issuer: {}, client_secret: ***, client_secret_env: {:?} }}",
            self.client_id, self.issuer, self.client_secret_env
        )
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StravaConfig {
    pub client_id: String,
    /// As Google's: the secret itself, or `client_secret_env`.
    #[serde(default)]
    pub client_secret: String,
    /// The environment variable holding the client secret (the deploy
    /// server: `OCW_STRAVA_CLIENT_SECRET`).
    #[serde(default)]
    pub client_secret_env: Option<String>,
    #[serde(default = "strava_authorize")]
    pub authorize_url: String,
    #[serde(default = "strava_token")]
    pub token_url: String,
    /// Ask for `activity:write` at sign-in (optional consent: the athlete
    /// can untick it), so the later upload (spec §2.8) needs no second
    /// authorization.
    #[serde(default = "yes")]
    pub ask_upload: bool,
    /// Send PKCE to Strava too (spec §9.1: PKCE everywhere; Strava
    /// ignores unknown parameters).
    #[serde(default = "yes")]
    pub pkce: bool,
    /// Strava's default application limits (requests per 15 minutes and
    /// per day); the backend stays below them.
    #[serde(default = "strava_15min")]
    pub limit_15min: u32,
    #[serde(default = "strava_day")]
    pub limit_day: u32,
}

fn strava_authorize() -> String {
    STRAVA_AUTHORIZE_URL.into()
}
fn strava_token() -> String {
    STRAVA_TOKEN_URL.into()
}
fn yes() -> bool {
    true
}
fn strava_15min() -> u32 {
    200
}
fn strava_day() -> u32 {
    2000
}

impl fmt::Debug for StravaConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "StravaConfig {{ client_id: {}, authorize_url: {}, token_url: {}, ask_upload: {}, client_secret: ***, client_secret_env: {:?} }}",
            self.client_id,
            self.authorize_url,
            self.token_url,
            self.ask_upload,
            self.client_secret_env
        )
    }
}

/// Requests per minute and client address on the token, device and
/// sign-in endpoints.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RateLimit {
    pub per_minute: u32,
    /// Trust `X-Forwarded-For` from this proxy address (the TLS reverse
    /// proxy in front); otherwise the peer address counts.
    pub trusted_proxy: Option<String>,
    /// E-mail accounts (spec 9.2 H5), per client address: sign-ups per
    /// hour, sign-ins with a password per minute, reset requests per hour.
    pub signup_per_hour: u32,
    pub signin_per_minute: u32,
    pub reset_per_hour: u32,
}

impl Default for RateLimit {
    fn default() -> Self {
        Self {
            per_minute: 30,
            trusted_proxy: None,
            signup_per_hour: 5,
            signin_per_minute: 10,
            reset_per_hour: 5,
        }
    }
}

/// A value still to be filled in: empty, or a placeholder containing
/// `CHANGE-ME` (the deploy kit renders those until the user registers the
/// app at the provider; spec 9.2 H2).
pub fn unfilled(v: &str) -> bool {
    v.trim().is_empty() || v.to_ascii_uppercase().contains("CHANGE-ME")
}

/// The client secret: the environment variable `env` names when it is set
/// and not empty, else the configured one.
fn resolve_secret(secret: &str, env: Option<&str>) -> String {
    env.and_then(|n| std::env::var(n).ok())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| secret.to_owned())
}

/// Why a provider cannot be used yet (`None`: ready). Names, never values.
fn not_ready(id: &str, secret: &str, env: Option<&str>) -> Option<String> {
    if unfilled(id) {
        return Some("client_id is not filled in".into());
    }
    if unfilled(&resolve_secret(secret, env)) {
        return Some(match env {
            Some(n) => format!("the client secret ({n}) is not set"),
            None => "client_secret is not filled in".into(),
        });
    }
    None
}

impl GoogleConfig {
    /// The configuration with the secret from the environment (if named).
    pub fn resolved(&self) -> Self {
        let mut c = self.clone();
        c.client_secret = resolve_secret(&self.client_secret, self.client_secret_env.as_deref());
        c
    }

    /// Why Google cannot be used yet (placeholders, a missing secret).
    pub fn not_ready(&self) -> Option<String> {
        not_ready(
            &self.client_id,
            &self.client_secret,
            self.client_secret_env.as_deref(),
        )
    }
}

impl StravaConfig {
    /// The configuration with the secret from the environment (if named).
    pub fn resolved(&self) -> Self {
        let mut c = self.clone();
        c.client_secret = resolve_secret(&self.client_secret, self.client_secret_env.as_deref());
        c
    }

    /// Why Strava cannot be used yet (placeholders, a missing secret).
    pub fn not_ready(&self) -> Option<String> {
        not_ready(
            &self.client_id,
            &self.client_secret,
            self.client_secret_env.as_deref(),
        )
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: Self = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// A development configuration: memory storage, the built-in clients.
    pub fn dev(issuer: &str) -> Self {
        Self {
            issuer: issuer.trim_end_matches('/').to_owned(),
            listen: default_listen(),
            audience: default_audience(),
            tokens: Lifetimes::default(),
            keys: KeyConfig::default(),
            storage: StorageConfig::default(),
            clients: Vec::new(),
            google: None,
            strava: None,
            rate_limit: RateLimit::default(),
            hearts: HeartsConfig::default(),
            mail: None,
            password: PasswordConfig::default(),
            ride_app: None,
            downloads: DownloadsConfig::default(),
            // The development worker: with OCW_PORTRAIT_TOKEN set (spec 9.2.1 P4).
            portraits: PortraitsConfig {
                worker_token_env: Some("OCW_PORTRAIT_TOKEN".into()),
                ..PortraitsConfig::default()
            },
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.issuer.ends_with('/') {
            return Err("issuer must not end with '/'".into());
        }
        let local = self.issuer.starts_with("http://127.0.0.1")
            || self.issuer.starts_with("http://localhost")
            || self.issuer.starts_with("http://[::1]");
        if !self.issuer.starts_with("https://") && !local {
            return Err("issuer must be https:// (http only on the loopback address)".into());
        }
        if let Some(app) = &self.ride_app {
            let local = app.starts_with("http://127.0.0.1")
                || app.starts_with("http://localhost")
                || app.starts_with("http://[::1]");
            if !(app.starts_with("https://") || local) || app.contains(['#', ' ', '"', '<', '>']) {
                return Err(
                    "ride_app must be an https:// URL (http only on the loopback address) without a fragment"
                        .into(),
                );
            }
        }
        for (key, url) in [
            ("downloads.releases", Some(&self.downloads.releases)),
            ("downloads.play", self.downloads.play.as_ref()),
        ] {
            if let Some(u) = url
                && (!u.starts_with("https://") || u.contains(['#', ' ', '"', '<', '>', '\'']))
            {
                return Err(format!("{key} must be an https:// URL"));
            }
        }
        if self.downloads.refresh_s == 0 {
            return Err("downloads.refresh_s must be at least 1".into());
        }
        if self.storage.kind == StorageKind::File && self.storage.path.is_none() {
            return Err("storage.kind = \"file\" needs storage.path".into());
        }
        if let Some(m) = &self.mail {
            if m.transport == MailTransport::Dir && m.dir.is_none() {
                return Err("mail.transport = \"dir\" needs mail.dir".into());
            }
            if m.from.parse::<lettre::message::Mailbox>().is_err() {
                return Err("mail.from is not a sender address (Name <address>)".into());
            }
            if m.transport == MailTransport::Smtp && crate::mail::smtp_addr(&m.smtp).is_none() {
                return Err("mail.smtp must be host:port".into());
            }
        }
        for c in self.clients() {
            for u in &c.redirect_uris {
                if u.contains('#') || u.contains('*') {
                    return Err(format!("client {}: redirect URI {u} must be exact", c.id));
                }
            }
        }
        Ok(())
    }

    /// The configured apps, or the built-in desktop, browser and kiosk
    /// clients (the browser's redirect URI is the issuer's `/app/` page
    /// only in development).
    ///
    /// The account page's own client (`ocw-account-web`, spec 9.2 H6) is
    /// always there: first-party, its one redirect URI the issuer's
    /// `/account/callback` – a configured entry of that id replaces it.
    pub fn clients(&self) -> Vec<ClientConfig> {
        let mut c = if self.clients.is_empty() {
            Self::default_clients()
        } else {
            self.clients.clone()
        };
        if !c.iter().any(|c| c.id == ocw_auth::CLIENT_ACCOUNT_WEB) {
            c.push(self.account_client());
        }
        c
    }

    /// The account page's client: redirect only to this issuer's
    /// `/account/callback`, no CORS, no device flow.
    pub fn account_client(&self) -> ClientConfig {
        ClientConfig {
            id: ocw_auth::CLIENT_ACCOUNT_WEB.into(),
            name: "your Open Cycling World account".into(),
            redirect_uris: vec![format!("{}/account/callback", self.issuer)],
            loopback_path: None,
            device: false,
            origins: Vec::new(),
        }
    }

    pub fn default_clients() -> Vec<ClientConfig> {
        vec![
            ClientConfig {
                id: ocw_auth::CLIENT_DESKTOP.into(),
                name: "Open Cycling World".into(),
                redirect_uris: Vec::new(),
                loopback_path: Some(ocw_auth::client::LOOPBACK_PATH.into()),
                device: false,
                origins: Vec::new(),
            },
            ClientConfig {
                id: ocw_auth::CLIENT_KIOSK.into(),
                name: "Open Cycling World kiosk".into(),
                redirect_uris: Vec::new(),
                loopback_path: None,
                device: true,
                origins: Vec::new(),
            },
            ClientConfig {
                id: ocw_auth::CLIENT_WEB.into(),
                name: "Open Cycling World in the browser".into(),
                redirect_uris: Vec::new(),
                loopback_path: None,
                device: false,
                origins: Vec::new(),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field names a serde struct reads (its derive's list).
    fn fields<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
        use serde::de::{Error, Visitor};
        struct Probe<'a>(&'a mut &'static [&'static str]);
        impl<'de> serde::Deserializer<'de> for Probe<'_> {
            type Error = serde::de::value::Error;
            fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
                Err(Error::custom("probe"))
            }
            fn deserialize_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Self::Error> {
                *self.0 = fields;
                Err(Error::custom("probe"))
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf option unit unit_struct newtype_struct seq tuple
                tuple_struct map enum identifier ignored_any
            }
        }
        let mut f: &'static [&'static str] = &[];
        let _ = T::deserialize(Probe(&mut f));
        assert!(!f.is_empty(), "{}", std::any::type_name::<T>());
        f
    }

    /// The rule (CLAUDE.md, spec 3.2.4): every key of the config has an
    /// example in `accounts.example.toml`, set or commented out, in its
    /// section – a new field fails here until it is documented there.
    #[test]
    fn every_config_key_is_in_the_example() {
        let text = include_str!("../accounts.example.toml");
        // (section, key) of every `key = ` line, set or commented out.
        let mut found: Vec<(String, String)> = Vec::new();
        let mut section = String::new();
        for line in text.lines() {
            let l = line.trim_start().trim_start_matches('#').trim_start();
            if let Some(h) = l.strip_prefix('[') {
                section = h.trim_matches(|c| c == '[' || c == ']').to_string();
            } else if let Some((k, _)) = l.split_once(" = ")
                && !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                found.push((section.clone(), k.to_string()));
            }
        }
        let mut lacking = Vec::new();
        let sections: [(&str, &[&str]); 13] = [
            ("mail", fields::<MailConfig>()),
            ("password", fields::<PasswordConfig>()),
            ("", fields::<Config>()),
            ("tokens", fields::<Lifetimes>()),
            ("keys", fields::<KeyConfig>()),
            ("storage", fields::<StorageConfig>()),
            ("clients", fields::<ClientConfig>()),
            ("google", fields::<GoogleConfig>()),
            ("strava", fields::<StravaConfig>()),
            ("rate_limit", fields::<RateLimit>()),
            ("hearts", fields::<HeartsConfig>()),
            ("downloads", fields::<DownloadsConfig>()),
            ("portraits", fields::<PortraitsConfig>()),
        ];
        for (s, keys) in sections {
            for k in keys {
                let is_section = s.is_empty() && sections.iter().any(|(n, _)| n == k);
                if !is_section && !found.iter().any(|(fs, fk)| fs == s && fk == k) {
                    lacking.push(format!("[{s}] {k}"));
                }
            }
        }
        assert!(
            lacking.is_empty(),
            "not in accounts.example.toml: {lacking:?}"
        );
    }

    #[test]
    fn example_config_parses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("accounts.example.toml");
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.google.is_some() && cfg.strava.is_some());
        // The mail and password sections are examples with the defaults.
        let mail = cfg.mail.clone().expect("[mail] in the example");
        let d = MailConfig::default();
        assert_eq!(
            (
                mail.smtp.as_str(),
                mail.per_address_hour,
                mail.per_address_day,
                mail.retry_hours
            ),
            (
                d.smtp.as_str(),
                d.per_address_hour,
                d.per_address_day,
                d.retry_hours
            )
        );
        assert_eq!(
            cfg.password.memory_kib,
            PasswordConfig::default().memory_kib
        );
        // The example's three apps and the account page's own client.
        let clients = cfg.clients();
        assert_eq!(clients.len(), 4);
        let page = clients
            .iter()
            .find(|c| c.id == ocw_auth::CLIENT_ACCOUNT_WEB)
            .unwrap();
        assert_eq!(
            page.redirect_uris,
            [format!("{}/account/callback", cfg.issuer)]
        );
        assert!(page.origins.is_empty() && !page.device && page.loopback_path.is_none());
        // Secrets never in debug output.
        let d = format!("{cfg:?}");
        assert!(
            !d.contains("GOOGLE-CLIENT-SECRET") && !d.contains("STRAVA-CLIENT-SECRET"),
            "{d}"
        );
    }

    #[test]
    fn validation() {
        let mut c = Config::dev("http://127.0.0.1:8480");
        assert!(c.validate().is_ok());
        c.issuer = "http://accounts.example.org".into();
        assert!(c.validate().is_err(), "plain http outside the loopback");
        c.issuer = "https://accounts.example.org/".into();
        assert!(c.validate().is_err());
        let mut c = Config::dev("https://accounts.example.org");
        c.storage.kind = StorageKind::File;
        assert!(c.validate().is_err());
        assert_eq!(Lifetimes::default().access_s, 600);
        // The mail settings (9.2 H4).
        let mut c = Config::dev("http://127.0.0.1:8480");
        c.mail = Some(MailConfig::default());
        assert!(c.validate().is_ok());
        c.mail.as_mut().unwrap().from = "not an address".into();
        assert!(c.validate().is_err());
        c.mail = Some(MailConfig {
            smtp: "nowhere".into(),
            ..MailConfig::default()
        });
        assert!(c.validate().is_err());
        c.mail = Some(MailConfig {
            transport: MailTransport::Dir,
            ..MailConfig::default()
        });
        assert!(c.validate().is_err(), "dir without mail.dir");
    }

    /// The deploy server's provider config (spec 9.2 H2): the secret by
    /// an environment variable; placeholders and a missing secret make
    /// the provider not ready (named, never with a value).
    #[test]
    fn provider_secrets_from_the_environment_and_placeholders() {
        let g: GoogleConfig = toml::from_str(
            r#"
client_id = "CHANGE-ME.apps.googleusercontent.com"
client_secret_env = "OCW_TEST_NO_SUCH_VARIABLE"
"#,
        )
        .unwrap();
        assert_eq!(g.not_ready().unwrap(), "client_id is not filled in");
        let mut g = g;
        g.client_id = "1234-made-up.apps.googleusercontent.com".into();
        assert_eq!(
            g.not_ready().unwrap(),
            "the client secret (OCW_TEST_NO_SUCH_VARIABLE) is not set"
        );
        g.client_secret = "made-up-secret".into();
        assert!(
            g.not_ready().is_none(),
            "the configured secret when the variable is unset"
        );
        assert_eq!(g.resolved().client_secret, "made-up-secret");
        // A set variable wins (PATH is set wherever the tests run).
        g.client_secret_env = Some("PATH".into());
        assert_eq!(g.resolved().client_secret, std::env::var("PATH").unwrap());
        assert!(!format!("{g:?}").contains("made-up-secret"));
        let s: StravaConfig = toml::from_str("client_id = \"CHANGE-ME\"\n").unwrap();
        assert!(s.not_ready().is_some());
        assert!(unfilled("") && unfilled("  ") && unfilled("x-change-me-x") && !unfilled("12345"));
    }

    #[test]
    fn postgres_storage_never_prints_its_url() {
        let cfg: Config = toml::from_str(
            r#"
issuer = "http://127.0.0.1:8480"
[storage]
kind = "postgres"
url = "postgres://ocw:not-a-real-password@127.0.0.1/ocw"
[hearts]
roots = ["keys/ocw-root.pub.json"]
"#,
        )
        .unwrap();
        assert_eq!(cfg.storage.kind, StorageKind::Postgres);
        assert!(cfg.storage.database_url().unwrap().contains("not-a-real"));
        assert!(!format!("{cfg:?}").contains("not-a-real"));
        assert_eq!(cfg.hearts.roots.len(), 1);
        let none = StorageConfig {
            kind: StorageKind::Postgres,
            url_env: Some("OCW_TEST_NO_SUCH_VARIABLE".into()),
            ..StorageConfig::default()
        };
        assert!(none.database_url().is_err());
    }
}
