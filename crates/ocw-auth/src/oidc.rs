//! The wire types of the backend's OIDC-shaped endpoints (spec §9.1):
//! discovery (OpenID Connect Discovery 1.0), token and error responses
//! (RFC 6749 §5), the device authorization (RFC 8628 §3.2), userinfo, and
//! the account API's answers.

use serde::{Deserialize, Serialize};

/// The device-code grant type (RFC 8628 §3.4).
pub const GRANT_DEVICE_CODE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The account page's one-time sign-in code (spec 9.2 *Sign-in from the
/// account page*): an app exchanges it at `/token` for its own session.
pub const GRANT_SIGNIN_CODE: &str = "urn:ocw:params:oauth:grant-type:signin-code";
/// What the apps ask for: an ID token, the profile, a refresh token.
pub const APP_SCOPE: &str = "openid profile offline_access";

/// The ways one can sign in (spec §9.1, 9.2 H5): Google and Strava
/// brokered by the backend, and an e-mail address with a password that the
/// backend keeps itself (`password`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Google,
    Strava,
    /// An e-mail address and a password (9.2 H5): `/authorize?provider=
    /// password` shows the backend's own sign-in form.
    Password,
}

impl Provider {
    /// The external providers the backend brokers (a redirect to them).
    pub const ALL: [Provider; 2] = [Provider::Google, Provider::Strava];
    /// Every way to sign in, the e-mail accounts included.
    pub const EVERY: [Provider; 3] = [Provider::Google, Provider::Strava, Provider::Password];

    pub fn id(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Strava => "strava",
            Self::Password => "password",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Strava => "Strava",
            Self::Password => "E-mail",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::EVERY.into_iter().find(|p| p.id() == s)
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// `/.well-known/openid-configuration`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    pub userinfo_endpoint: String,
    pub revocation_endpoint: String,
    pub device_authorization_endpoint: String,
    #[serde(default)]
    pub response_types_supported: Vec<String>,
    #[serde(default)]
    pub grant_types_supported: Vec<String>,
    #[serde(default)]
    pub subject_types_supported: Vec<String>,
    #[serde(default)]
    pub id_token_signing_alg_values_supported: Vec<String>,
    #[serde(default)]
    pub code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    pub token_endpoint_auth_methods_supported: Vec<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
    #[serde(default)]
    pub claims_supported: Vec<String>,
    /// RFC 9207: the redirect carries `iss` (mix-up defence).
    #[serde(default)]
    pub authorization_response_iss_parameter_supported: bool,
    /// OCW extension: the providers this backend offers. Names this app
    /// does not know (a newer server's, e.g. e-mail sign-in) are left out,
    /// never an error (spec 9.2 H3: released apps keep signing in).
    #[serde(default, deserialize_with = "known_providers")]
    pub ocw_providers: Vec<Provider>,
    /// OCW extension: the account API (link, unlink, export, delete).
    #[serde(default)]
    pub ocw_account_endpoint: Option<String>,
}

/// The providers of a list this app knows, in order; unknown names skipped.
fn known_providers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Provider>, D::Error> {
    let names = Vec::<String>::deserialize(d)?;
    Ok(names.iter().filter_map(|n| Provider::parse(n)).collect())
}

impl Discovery {
    /// The document of a backend at `issuer` (no trailing slash).
    pub fn for_issuer(issuer: &str, providers: Vec<Provider>) -> Self {
        let e = |p: &str| format!("{issuer}{p}");
        let v = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        Self {
            issuer: issuer.to_owned(),
            authorization_endpoint: e("/authorize"),
            token_endpoint: e("/token"),
            jwks_uri: e("/jwks"),
            userinfo_endpoint: e("/userinfo"),
            revocation_endpoint: e("/revoke"),
            device_authorization_endpoint: e("/device_authorization"),
            response_types_supported: v(&["code"]),
            grant_types_supported: v(&[
                "authorization_code",
                "refresh_token",
                GRANT_DEVICE_CODE,
                GRANT_SIGNIN_CODE,
            ]),
            subject_types_supported: v(&["public"]),
            id_token_signing_alg_values_supported: v(&[crate::jwt::ALG]),
            code_challenge_methods_supported: v(&[crate::pkce::METHOD]),
            token_endpoint_auth_methods_supported: v(&["none"]),
            scopes_supported: v(&["openid", "profile", "offline_access"]),
            claims_supported: v(&["sub", "name", "providers", "auth_time"]),
            authorization_response_iss_parameter_supported: true,
            ocw_providers: providers,
            ocw_account_endpoint: Some(e("/account")),
        }
    }
}

/// A successful token response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print tokens (spec §9.1: no tokens in logs).
        write!(
            f,
            "TokenResponse {{ expires_in: {}, refresh: {}, id_token: {}, tokens: *** }}",
            self.expires_in,
            self.refresh_token.is_some(),
            self.id_token.is_some()
        )
    }
}

/// An OAuth error (RFC 6749 §5.2, RFC 8628 §3.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

impl ErrorResponse {
    pub fn new(error: &str, description: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            error_description: Some(description.into()),
        }
    }
}

/// The device authorization response (RFC 8628 §3.2).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_uri_complete: Option<String>,
    pub expires_in: i64,
    #[serde(default = "default_interval")]
    pub interval: i64,
}

fn default_interval() -> i64 {
    5
}

impl std::fmt::Debug for DeviceAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "DeviceAuthorization {{ user_code: {}, uri: {}, expires_in: {}, interval: {}, device_code: *** }}",
            self.user_code, self.verification_uri, self.expires_in, self.interval
        )
    }
}

/// A provider linked to the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedProvider {
    pub provider: Provider,
    /// The name at the provider (Google's name, the Strava athlete's).
    pub name: String,
    pub linked_at: i64,
    /// Strava: uploads allowed (`activity:write` granted, spec §2.8).
    #[serde(default)]
    pub upload: bool,
}

/// The linked providers this app knows, in order; unknown names skipped.
fn known_linked<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<LinkedProvider>, D::Error> {
    #[derive(Deserialize)]
    struct Raw {
        provider: String,
        name: String,
        linked_at: i64,
        #[serde(default)]
        upload: bool,
    }
    let raw = Vec::<Raw>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|r| {
            Some(LinkedProvider {
                provider: Provider::parse(&r.provider)?,
                name: r.name,
                linked_at: r.linked_at,
                upload: r.upload,
            })
        })
        .collect())
}

/// `userinfo` (OpenID Connect Core §5.3) with our claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub sub: String,
    pub name: String,
    /// Unknown provider names are skipped, never an error – like
    /// discovery's `ocw_providers` (a newer server's sign-in method must
    /// not break a released app's account page).
    #[serde(default, deserialize_with = "known_linked")]
    pub providers: Vec<LinkedProvider>,
    /// Google's address, when Google is linked (Strava gives none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// The answer of `POST /account/link`: a one-time ticket for the
/// authorization request that links another provider.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkTicket {
    pub link_ticket: String,
    pub expires_in: i64,
}

impl std::fmt::Debug for LinkTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "LinkTicket {{ expires_in: {}, ticket: *** }}",
            self.expires_in
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_servers_providers_are_skipped() {
        let d = Discovery::for_issuer("https://id.example", vec![Provider::Google]);
        let json = serde_json::to_string(&d).unwrap().replace(
            r#""ocw_providers":["google"]"#,
            r#""ocw_providers":["google","passkey","x"]"#,
        );
        assert!(json.contains("passkey"));
        assert_eq!(
            serde_json::from_str::<Discovery>(&json)
                .unwrap()
                .ocw_providers,
            [Provider::Google]
        );
    }

    #[test]
    fn a_newer_servers_linked_providers_are_skipped_in_userinfo() {
        // Released apps broke on "password" here (9.2 H3): an unknown
        // provider in the account's list must be skipped, not an error.
        let json = r#"{"sub":"acc-1","name":"Ada Rider","providers":[
            {"provider":"google","name":"Ada Rider","linked_at":1},
            {"provider":"passkey","name":"Ada's key","linked_at":2},
            {"provider":"password","name":"ada@example.org","linked_at":3}]}"#;
        let u: UserInfo = serde_json::from_str(json).unwrap();
        let names: Vec<_> = u.providers.iter().map(|p| p.provider).collect();
        assert_eq!(names, [Provider::Google, Provider::Password]);
        // Our own output still reads back unchanged.
        let back: UserInfo = serde_json::from_str(&serde_json::to_string(&u).unwrap()).unwrap();
        assert_eq!(back, u);
    }

    #[test]
    fn discovery_round_trip_and_providers() {
        let d = Discovery::for_issuer("https://id.example", vec![Provider::Google]);
        assert_eq!(d.token_endpoint, "https://id.example/token");
        assert_eq!(d.code_challenge_methods_supported, ["S256"]);
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains(r#""ocw_providers":["google"]"#), "{json}");
        assert_eq!(serde_json::from_str::<Discovery>(&json).unwrap(), d);
        assert_eq!(Provider::parse("strava"), Some(Provider::Strava));
        assert_eq!(Provider::parse("facebook"), None);
        // E-mail accounts (9.2 H5): parsed, not one of the brokered ones.
        assert_eq!(Provider::parse("password"), Some(Provider::Password));
        assert!(!Provider::ALL.contains(&Provider::Password));
        assert_eq!(
            serde_json::to_string(&Provider::Password).unwrap(),
            r#""password""#
        );
    }

    #[test]
    fn secrets_stay_out_of_debug_output() {
        let t = TokenResponse {
            access_token: "AT-secret".into(),
            token_type: "Bearer".into(),
            expires_in: 600,
            refresh_token: Some("RT-secret".into()),
            id_token: None,
            scope: None,
        };
        let d = DeviceAuthorization {
            device_code: "DC-secret".into(),
            user_code: "BCDF-GHJK".into(),
            verification_uri: "https://id.example/device".into(),
            verification_uri_complete: None,
            expires_in: 600,
            interval: 5,
        };
        let l = LinkTicket {
            link_ticket: "LT-secret".into(),
            expires_in: 300,
        };
        for s in [format!("{t:?}"), format!("{d:?}"), format!("{l:?}")] {
            assert!(!s.contains("secret"), "{s}");
        }
        let parsed: DeviceAuthorization = serde_json::from_str(
            r#"{"device_code":"d","user_code":"u","verification_uri":"v","expires_in":9}"#,
        )
        .unwrap();
        assert_eq!(parsed.interval, 5, "RFC 8628 default");
    }
}
