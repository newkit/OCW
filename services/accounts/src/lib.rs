//! The accounts backend of Open Cycling World (spec §9.1): sign-in with
//! **Google** (OpenID Connect) and **Strava** (OAuth 2), brokered by our
//! own token issuer – no separate identity server.
//!
//! The endpoints are shaped like an OpenID Connect provider
//! (`/.well-known/openid-configuration`, `/authorize`, `/token`, `/jwks`,
//! `/device_authorization`, `/revoke`, `/userinfo`), so Keycloak or
//! Authentik can replace this broker later without changing the apps. The
//! apps are public clients with PKCE: the desktop through the system
//! browser and a loopback redirect (RFC 8252), the browser app with a
//! redirect, kiosks and headsets with the device flow (RFC 8628). The game
//! server checks our access tokens against the JWKS (`ocw_auth::Verifier`).
//!
//! - [`service::AuthService`]: the flows, transport-free,
//! - [`routes`]: the axum router and [`serve`],
//! - [`store`]: the account storage trait, in memory or a private JSON
//!   file; [`pg`]: PostgreSQL (4O W5a, the hosted backend: accounts,
//!   workshop and hearts),
//! - [`workshop`]: the account's bikes, parts and kit, the hearts ledger,
//!   purchases and sales, and the hearts of rides (4O W5c / W5d, Q18–Q21),
//! - [`keys`]: Ed25519 signing keys with rotation, [`secrets`]: provider
//!   tokens encrypted at rest, [`limits`]: rate limits,
//! - [`providers`]: Google and Strava, [`fake`]: in-process fake Google and
//!   Strava servers (and an SMTP sink) for the tests and `ocw-server
//!   --auth-dev`,
//! - [`email`]: e-mail accounts with a password (9.2 H5; [`password`]:
//!   Argon2id and the rules, [`email_store`]: their storage and the mail
//!   outbox), [`mail`] / [`templates`]: the mails (9.2 H4).
//!
//! Secrets (client secrets, keys, tokens) never appear in logs or debug
//! output.

// The account page on the website (9.2 H6).
pub mod account_page;
mod account_routes;
pub mod config;
// The account page's *Download OCW* (9.2 H6): the newest release.
pub mod downloads;
// E-mail accounts (9.2 H5): sign-up, sign-in, reset, an added password.
pub mod email;
pub mod email_store;
pub mod fake;
pub mod http;
pub mod keys;
pub mod limits;
// The outgoing mail (9.2 H4): the outbox, SMTP to the local Postfix.
pub mod mail;
pub mod pages;
pub mod password;
#[cfg(feature = "postgres")]
pub mod pg;
pub mod providers;
pub mod templates;
// The rider's portrait (spec 9.2.1 P2, P4).
pub mod portraits;
// The rider of an account (4O W5b).
pub mod riders;
pub mod routes;
pub mod secrets;
pub mod service;
pub mod signin_code;
pub mod store;
// Web sessions of the website (9.2 H6).
pub mod wall;
pub mod web;
pub mod workshop;

use std::sync::Arc;

pub use config::Config;
pub use routes::{router, serve};
pub use service::AuthService;

/// The service's clock (Unix seconds); tests move it.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// What another backend module adds to an account's export and deletion
/// (spec §12: training data, the workshop's hearts and parts …).
pub trait AccountHooks: Send + Sync {
    /// The module's name in the export.
    fn name(&self) -> &str;
    /// The module's data of the account (JSON).
    fn export(&self, account: &str) -> serde_json::Value;
    /// Deletes the module's data of the account.
    fn delete(&self, account: &str);
}

/// `N` bytes from the OS's random source.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the OS random source works");
    b
}

/// An opaque 256-bit random token (base64url).
pub fn random_token() -> String {
    ocw_auth::random_token(&random_bytes::<32>())
}
