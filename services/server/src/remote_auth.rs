//! The access token check against a separate accounts backend (spec 9.1.1
//! *Game server*, 9.2 H3): `ocw-server --auth-issuer URL` checks the
//! tokens of that issuer with the keys of its JWKS – fetched through its
//! discovery document, or straight from `--auth-jwks-url` when the server
//! reaches the backend by another address than its public name (the
//! deploy server: the public name points to the LAN address there, where
//! the outside port does not exist, so it reads `http://127.0.0.1:8480/jwks`
//! while still checking the public issuer string). Native only.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Where the keys come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySource {
    /// The issuer the tokens must name (no trailing `/`).
    pub issuer: String,
    /// The JWKS read directly (`None`: the one the issuer's discovery
    /// names).
    pub jwks_url: Option<String>,
}

impl KeySource {
    pub fn new(issuer: &str, jwks_url: Option<&str>) -> Self {
        Self {
            issuer: issuer.trim().trim_end_matches('/').to_owned(),
            jwks_url: jwks_url
                .map(|u| u.trim().to_owned())
                .filter(|u| !u.is_empty()),
        }
    }

    /// Fetches the keys once.
    pub fn fetch(&self) -> Result<ocw_auth::Jwks, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let get = |url: &str| -> Result<String, String> {
            agent
                .get(url)
                .call()
                .and_then(|mut r| r.body_mut().read_to_string())
                .map_err(|e| format!("{url}: {e}"))
        };
        let jwks_url = match &self.jwks_url {
            Some(u) => u.clone(),
            None => {
                let issuer = &self.issuer;
                let disc: ocw_auth::oidc::Discovery = serde_json::from_str(&get(&format!(
                    "{issuer}/.well-known/openid-configuration"
                ))?)
                .map_err(|e| format!("{issuer}: {e}"))?;
                if disc.issuer != *issuer {
                    return Err(format!(
                        "{issuer}: the discovery names another issuer ({})",
                        disc.issuer
                    ));
                }
                disc.jwks_uri
            }
        };
        serde_json::from_str(&get(&jwks_url)?).map_err(|e| format!("{jwks_url}: {e}"))
    }

    /// A verifier for `audience` with the keys fetched now (none yet when
    /// the backend is away: signed-in riders are refused until it
    /// answers), kept fresh by [`refresh_keys`].
    pub fn start(&self, audience: &str) -> Arc<ocw_auth::Verifier> {
        let keys = self.fetch().unwrap_or_else(|e| {
            tracing::warn!(%e, "JWKS not available yet: signed-in riders are refused until it is");
            ocw_auth::Jwks::default()
        });
        let verifier = Arc::new(ocw_auth::Verifier::new(&self.issuer, audience, keys));
        refresh_keys(self.clone(), verifier.clone());
        verifier
    }
}

/// Keeps a remote backend's keys fresh: every five minutes, and soon after
/// a token named an unknown key (at most every 30 s).
pub fn refresh_keys(source: KeySource, verifier: Arc<ocw_auth::Verifier>) {
    let _ = thread::Builder::new()
        .name("ocw-jwks".into())
        .spawn(move || {
            let mut last: Option<Instant> = None;
            loop {
                let due = last.is_none_or(|t| {
                    t.elapsed() >= Duration::from_secs(300)
                        || (t.elapsed() >= Duration::from_secs(30) && verifier.take_stale())
                });
                if due {
                    last = Some(Instant::now());
                    match source.fetch() {
                        Ok(keys) => {
                            tracing::debug!(keys = keys.keys.len(), "JWKS refreshed");
                            verifier.set_keys(keys);
                        }
                        Err(e) => tracing::warn!(%e, "JWKS fetch failed"),
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
}
